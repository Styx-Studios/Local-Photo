//! What holds an update back, what the end of the session writes, and whose the keyboard is under the card
//! of an update.

use std::sync::atomic::Ordering;
use std::time::Duration;

use egui::{Event, Key, Modifiers, pos2};
use localphoto_catalog::{MemStore, PhotoId};
use localphoto_engine::Session;
use localphoto_engine::activity::Cancel;
use localphoto_engine::library::LibraryStores;
use serde_json::{Value, json};
use web_time::Instant;

use super::{Progress, STUCK};
use crate::headless::Headless;
use crate::state::{Dialog, RightPanel, ViewMode};
use crate::tests_quit_unsaved::Unplugged;
use crate::{LocalPhotoApp, Services, updates_ui};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

fn demo() -> LocalPhotoApp {
    let mut app = LocalPhotoApp::new(Session::with_demo(), Services { png: None, ..Default::default() });
    app.ui.settings.check_updates_at_startup = false;
    app
}

fn window(app: LocalPhotoApp) -> Headless {
    let mut h = Headless::new(app, [1300.0, 1000.0], 1.0);
    assert!(h.settle(SETTLE), "the window settles");
    h
}

fn frames(h: &mut Headless, n: usize) {
    for _ in 0..n {
        h.step();
    }
}

fn card(h: &Headless) -> bool {
    updates_ui::prompt_open(&h.app)
}

/// The library of `store`, as one start of the app opens it.
fn library(store: &Unplugged) -> LocalPhotoApp {
    let mut session = Session::new();
    let stores = LibraryStores { dir: "library".into(), catalog: Box::new(store.clone()), files: Box::new(MemStore::new()), on_disk: false };
    session.open_library_in(stores, true).unwrap();
    LocalPhotoApp::new(session, Services { png: None, ..Default::default() })
}

fn exposure(app: &LocalPhotoApp, id: PhotoId) -> f64 {
    app.session.develop_of(id).unwrap().light.exposure
}

/// Both notices of a session that ends → how many times the preferences were written.
fn session_ends(app: &mut LocalPhotoApp) -> usize {
    let mut saves = 0;
    app.save_for_session_end(|_| saves += 1);
    app.save_for_session_end(|_| saves += 1);
    saves
}

/// Whether the card of an update may close the app now.
fn can_close(app: &mut LocalPhotoApp) -> bool {
    !app.holds_open_work(&egui::Context::default(), Instant::now())
}

/// Selects the first photo of the view.
fn select_first(app: &mut LocalPhotoApp) -> PhotoId {
    let id = app.session.visible_cloned()[0];
    app.run("library.select", json!({"ids": [id.0], "active": id.0})).unwrap();
    id
}

// ------------------------------------------------------------------------------- the session ends

#[test]
fn the_end_of_the_session_keeps_the_adjustment_being_dragged() {
    let store = Unplugged::default();
    let mut app = library(&store);
    let id = select_first(&mut app);
    app.session.begin_interaction("Exposure").unwrap();
    app.run("develop.set", json!({"values": {"light.exposure": 1.5}})).unwrap();
    assert!(app.session.interaction.is_some(), "still being dragged");
    assert_eq!(session_ends(&mut app), 2, "the preferences are written at both notices");
    assert!(app.ui.dialog.is_none() && app.quit_prompt.is_none(), "nobody would answer a question");
    // Killed: what the next start reads is what is on the disk now.
    let next = library(&store);
    assert!((exposure(&next, id) - 1.5).abs() < 1e-6, "{}", exposure(&next, id));
    drop(app);
}

#[test]
fn the_end_of_the_session_keeps_the_text_of_an_open_field() {
    let store = Unplugged::default();
    let mut app = library(&store);
    let id = select_first(&mut app);
    (app.ui.view, app.ui.right) = (ViewMode::Detail, RightPanel::Info);
    let mut h = window(app);
    assert_eq!(h.request("ui.clickWidget", json!({"id": "field:title"}), T)["ok"], true);
    assert_eq!(h.request("ui.text", json!({"text": "Harbour"}), T)["ok"], true);
    frames(&mut h, 2);
    let title = |app: &LocalPhotoApp| app.session.catalog.photo(id).unwrap().meta.title.clone();
    assert!(!title(&h.app).contains("Harbour"), "a field saves when it is left");
    session_ends(&mut h.app);
    let saved = title(&library(&store));
    assert!(saved.contains("Harbour"), "{saved:?}");
    // Called off: the field is still open, and leaving it as it is saves nothing again.
    let undo = h.app.session.undo.len();
    assert_eq!(h.request("ui.key", json!({"key": "Tab"}), T)["ok"], true);
    frames(&mut h, 2);
    assert_eq!((title(&h.app), h.app.session.undo.len()), (saved, undo));
}

/// Changes a disk refused are tried again, whatever else goes wrong.
#[test]
fn the_end_of_the_session_writes_what_the_disk_refused_before() {
    let store = Unplugged::default();
    let mut app = library(&store);
    let id = select_first(&mut app);
    store.fail.store(true, Ordering::SeqCst);
    assert!(app.run("photo.rate", json!({"ids": [id.0], "rating": 4})).is_err());
    assert!(app.session.unsaved().is_some());
    store.fail.store(false, Ordering::SeqCst);
    app.save_for_session_end(|_| panic!("a test's"));
    assert!(app.session.unsaved().is_none());
    assert_eq!(library(&store).session.catalog.photo(id).unwrap().rating, 4);
}

#[test]
fn a_panic_in_the_preferences_does_not_lose_the_sidecars() {
    let dir = localphoto_testkit::scratch("session-end");
    let (mut app, id) = crate::tests_recheck::app_with_stale_photo(&dir);
    app.run("library.xmpPreferences", json!({"autoWrite": true})).unwrap();
    app.run("library.select", json!({"ids": [id.0], "active": id.0})).unwrap();
    app.session.begin_interaction("Exposure").unwrap();
    app.run("develop.set", json!({"values": {"light.exposure": 1.5}})).unwrap();
    let sidecar = dir.join("files/one.xmp");
    assert!(!sidecar.exists(), "not while it is dragged");
    let mut then = None;
    app.save_for_session_end(|app| {
        // (checked outside: a check that fails here is one more panic that is caught)
        then = Some((app.session.interaction.is_none(), sidecar.exists(), app.session.unsaved_sidecars()));
        panic!("a test's");
    });
    assert_eq!(then, Some((true, false, 1)), "the library, which can't be made again, comes before a sidecar, which can");
    assert!(sidecar.exists() && app.session.unsaved_sidecars() == 0);
    assert!(!app.session.defer_sidecars, "called off: they go back to being written at once");
}

/// The window asks whether a file is there on another thread, and only for the photos it shows: one it never showed is
/// asked about at the end, and a share that doesn't answer doesn't keep the session.
#[test]
fn the_end_of_the_session_asks_for_the_files_nobody_looked_at() {
    for answers in [true, false] {
        let dir = localphoto_testkit::scratch("session-end-unseen");
        let (mut app, id) = crate::tests_recheck::app_with_stale_photo(&dir);
        app.run("library.xmpPreferences", json!({"autoWrite": true})).unwrap();
        app.session.media.availability.set_probe(std::sync::Arc::new(move |path| {
            if !answers {
                std::thread::sleep(Duration::from_secs(20));
            }
            std::path::Path::new(path).exists()
        }));
        app.session.media.availability.run_in_background(std::sync::Arc::new(|| {}));
        let rate = |app: &mut LocalPhotoApp| {
            app.run("photo.rate", json!({"ids": [id.0], "rating": 4})).unwrap();
            assert_eq!(app.session.unsaved_sidecars(), 1);
        };
        if answers {
            // (an answer that comes is waited for, however slow this machine is)
            app.save_for_session_end_within(Duration::from_secs(300), rate);
        } else {
            let start = Instant::now();
            app.save_for_session_end(rate);
            assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
        }
        assert_eq!((dir.join("files/one.xmp").exists(), app.session.unsaved_sidecars()), (answers, usize::from(!answers)));
    }
}

// --------------------------------------------------------------------------- what holds an update

#[test]
fn an_update_waits_for_everything_a_close_would_lose() {
    type Case = (&'static str, fn(&mut LocalPhotoApp));
    let cases: &[Case] = &[
        ("an adjustment being dragged", |app| app.session.begin_interaction("Exposure").unwrap()),
        ("a dialog", |app| app.ui.dialog = Some(Dialog::RenameKeyword { from: "a".into(), to: "a".into() })),
        ("the command palette", |app| app.palette.open()),
        ("a notice", |app| app.notices.push("presets.json is damaged".into())),
        ("a question about quitting", |app| app.quit_prompt = Some(crate::QuitPrompt::Unsaved("1 change".into()))),
        ("a slideshow", |app| {
            app.run("view.slideshow", json!({})).unwrap();
        }),
        ("input the control channel has yet to give", |app| app.synthetic.push(Event::Text("a".into()))),
    ];
    for (what, open) in cases {
        let mut app = demo();
        select_first(&mut app);
        assert!(can_close(&mut app), "nothing to lose");
        open(&mut app);
        assert!(!can_close(&mut app), "{what}: the update closes over it");
    }
}

#[test]
fn an_update_waits_for_changes_the_disk_refused() {
    let store = Unplugged::default();
    let mut app = library(&store);
    assert!(can_close(&mut app));
    store.fail.store(true, Ordering::SeqCst);
    assert!(app.run("album.create", json!({"name": "Kept"})).is_err());
    assert!(!can_close(&mut app));
}

/// Import, export, merge, denoise and downloads are all tasks of the activity stack, whether they can be
/// cancelled or not; the face scan is one too, but goes on at the next start from where it was.
#[test]
fn an_update_waits_for_work_in_the_background() {
    for (kind, waits) in [("import", true), ("export", true), ("denoise", true), ("faces", false), ("facesGpu", false)] {
        for cancel in [Cancel::No, Cancel::Yes] {
            let mut app = demo();
            let task = app.session.activity.start(kind, "Working", cancel);
            assert_eq!(can_close(&mut app), !waits, "{kind}");
            drop(task);
            assert!(can_close(&mut app), "{kind}: it ended");
        }
    }
}

#[test]
fn work_that_never_ends_does_not_hold_an_update_for_good() {
    let (mut progress, start) = (Progress::default(), Instant::now());
    let second = Duration::from_secs(1);
    assert!(!progress.moving(String::new(), start));
    assert!(progress.moving("import 1".into(), start));
    assert!(progress.moving("import 1".into(), start + STUCK - second));
    assert!(!progress.moving("import 1".into(), start + STUCK), "nothing new for {STUCK:?}");
    // It moved after all.
    assert!(progress.moving("import 2".into(), start + STUCK));
    assert!(progress.moving("import 2".into(), start + STUCK * 2 - second));
    // The same through the app.
    let (mut app, ctx) = (demo(), egui::Context::default());
    let _task = app.session.activity.start("import", "Importing", Cancel::Yes);
    assert!(app.holds_open_work(&ctx, start));
    assert!(!app.holds_open_work(&ctx, start + STUCK));
}

/// `develop.beginInteraction` from a program that never sends the end of it.
#[test]
fn an_adjustment_nobody_ends_does_not_hold_an_update_for_good() {
    let (mut app, ctx) = (demo(), egui::Context::default());
    let start = Instant::now();
    select_first(&mut app);
    app.run("develop.beginInteraction", json!({"label": "Exposure"})).unwrap();
    assert!(app.holds_open_work(&ctx, start));
    // Each change begins the wait again.
    app.run("develop.set", json!({"values": {"light.exposure": 1.0}})).unwrap();
    assert!(app.session.interaction.is_some() && app.holds_open_work(&ctx, start + STUCK));
    assert!(!app.holds_open_work(&ctx, start + STUCK * 2));
}

#[test]
fn an_update_waits_for_a_held_button_and_for_text_being_typed() {
    let mut app = demo();
    let ctx = egui::Context::default();
    let pos = pos2(5.0, 5.0);
    let press = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let mut pass = |events: Vec<Event>, field: bool| {
        let mut text = String::from("Sky");
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            if field {
                ui.text_edit_singleline(&mut text).request_focus();
            }
        });
        out.textures_delta.clear();
        app.holds_open_work(&ctx, Instant::now())
    };
    assert!(pass(vec![Event::PointerMoved(pos), press(true)], false), "a button is down");
    assert!(!pass(vec![press(false)], false), "let go, as on the card's own button");
    assert!(pass(vec![], true), "a field has the keyboard");
}

/// The real card, as each frame shows it: over open work UPDATE AND RESTART is refused and nothing is installed.
///
/// A program run by cargo is offered only the download, unless a variable says otherwise, and a debug build alone
/// reads it: the test runs itself again with that variable. The release has no file for any system, so not even
/// an app that forgets to refuse gets to the network.
#[cfg(debug_assertions)]
#[test]
fn the_update_card_of_the_frame_refuses_over_open_work() {
    use egui_kittest::kittest::Queryable;
    const NAME: &str = "closing::tests::the_update_card_of_the_frame_refuses_over_open_work";
    if std::env::var_os(craft_update::self_update::DEV_VAR).is_none() {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again.args(["--exact", NAME, "--nocapture"]).env(craft_update::self_update::DEV_VAR, "1").env_remove("CRAFT_UPDATE_TEST_DIR");
        let again = again.output().unwrap();
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(again.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&again.stderr));
        return;
    }
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1300.0, 1000.0)).build_ui_state(
        |ui, app: &mut LocalPhotoApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        demo(),
    );
    h.run_steps(5);
    let _import = h.state().session.activity.start("import", "Importing", Cancel::Yes);
    h.state_mut().offer_update_for_test("Local Photo 99.0.0");
    h.run_steps(5);
    h.get_by_label("UPDATE AND RESTART").click();
    h.run_steps(3);
    h.get_by_label_contains("Save or close your open work first");
}

// ------------------------------------------------------------------- the offer and the app's questions

/// Every way of closing asks `may_close`: held back, it takes the offer off its question; when it goes on, or
/// there is nothing to ask, the card is left alone.
#[test]
fn a_close_that_asks_first_takes_the_offer_off_the_screen() {
    let mut app = demo();
    app.offer_update_for_test("Local Photo 99.0.0");
    assert!(crate::panels::notices::may_close(&mut app));
    assert!(updates_ui::prompt_open(&app), "nothing was asked");
    let _import = app.session.activity.start("import", "Importing", Cancel::Yes);
    assert!(!crate::panels::notices::may_close(&mut app));
    assert!(app.quit_prompt.is_some() && !updates_ui::prompt_open(&app), "the question would be under the card");
}

/// What the check at start finds waits for the question on the screen, and is not lost.
#[test]
fn an_offer_waits_for_the_dialog_on_the_screen() {
    let mut app = demo();
    app.find_update_for_test();
    app.ui.dialog = Some(Dialog::RenameKeyword { from: "a".into(), to: "a".into() });
    let mut h = Headless::new(app, [1300.0, 1000.0], 1.0);
    // More than the check's thread needs to give its answer.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        h.step();
        assert!(!card(&h), "over the dialog");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.app.ui.dialog = None;
    assert!(h.step_until(Duration::from_secs(30), card), "the offer was lost");
    // A dialog that opens under it, as the control channel can open one, is not left there.
    h.app.ui.dialog = Some(Dialog::RenameKeyword { from: "a".into(), to: "a".into() });
    frames(&mut h, 3);
    assert!(!card(&h));
}

// ------------------------------------------------------------------------------- the card's keyboard

/// What a key could change: the photo shown, the selection, its rating and flag, how many photos there are, the
/// view and its zoom, and the question asked.
fn state(h: &mut Headless) -> String {
    let photos = h.app.session.visible_cloned().len();
    let session = &h.app.session;
    let photo = session.catalog.photo(session.active().unwrap()).unwrap();
    let ui = &h.app.ui;
    let shown = (ui.view, ui.zoom, &ui.dialog, h.quit_requested());
    format!("{:?} {:?} {} {:?} {photos} {shown:?}", photo.id, session.selected(), photo.rating, photo.flag)
}

/// `key` as the system gives it, with the text it types.
fn press(h: &mut Headless, key: Key, text: Option<&str>) {
    let event = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: Modifiers::NONE };
    h.events.push(event(true));
    h.events.extend(text.map(|text| Event::Text(text.into())));
    h.step();
    h.events.push(event(false));
    frames(h, 3);
}

/// Every key that rates, flags, deletes, moves or opens. With the card up none acts; without it each does, or the
/// test would prove nothing.
#[test]
fn no_key_reaches_the_photos_under_the_card() {
    let keys: [(Key, Option<&str>); 17] = [
        (Key::Num0, Some("0")),
        (Key::Num1, Some("1")),
        (Key::Num2, Some("2")),
        (Key::Num3, Some("3")),
        (Key::Num4, Some("4")),
        (Key::Num5, Some("5")),
        (Key::P, Some("p")),
        (Key::X, Some("x")),
        (Key::U, Some("u")),
        (Key::Delete, None),
        (Key::ArrowLeft, None),
        (Key::ArrowRight, None),
        (Key::ArrowUp, None),
        (Key::ArrowDown, None),
        (Key::Space, Some(" ")),
        (Key::Enter, None),
        (Key::Escape, None),
    ];
    let mut idle = Vec::new();
    for (key, text) in keys {
        let mut app = demo();
        let photos = app.session.visible_cloned();
        let id = photos[photos.len() / 2].0;
        app.run("library.select", json!({"ids": [id], "active": id})).unwrap();
        app.run("photo.rate", json!({"rating": if key == Key::Num3 { 2 } else { 3 }})).unwrap();
        app.run("photo.flag", json!({"flag": if key == Key::U { "pick" } else { "none" }})).unwrap();
        let loupe = matches!(key, Key::Space | Key::Escape);
        app.ui.view = if loupe { ViewMode::Detail } else { ViewMode::PhotoGrid };
        let mut h = window(app);
        h.app.offer_update_for_test("Local Photo 99.0.0");
        frames(&mut h, 3);
        assert!(card(&h));
        let before = state(&mut h);
        press(&mut h, key, text);
        assert_eq!(state(&mut h), before, "{key:?} acted under the card");
        // Esc is the card's LATER.
        updates_ui::step_aside(&mut h.app);
        frames(&mut h, 3);
        assert!(!card(&h));
        assert_eq!(state(&mut h), before);
        press(&mut h, key, text);
        if state(&mut h) == before {
            idle.push(key);
        }
    }
    assert!(idle.is_empty(), "without the card these do nothing either: {idle:?}");
}

/// The strip in the corner is no question: an update may download, or wait, for as long as the person works.
#[test]
fn the_keys_go_on_working_with_the_strip_of_an_update_on_the_screen() {
    let mut app = demo();
    let id = select_first(&mut app);
    app.run("photo.rate", json!({"rating": 3})).unwrap();
    app.ui.view = ViewMode::PhotoGrid;
    let _other_window = app.update_waits_elsewhere_for_test();
    let mut h = Headless::new(app, [1300.0, 1000.0], 1.0);
    assert!(h.step_until(Duration::from_secs(30), card), "no strip");
    assert!(h.settle(SETTLE));
    assert!(card(&h) && h.view.ctx.memory(|m| m.top_modal_layer()).is_none(), "the strip, and not the card");
    let rating = |h: &Headless| h.app.session.catalog.photo(id).unwrap().rating;
    press(&mut h, Key::Num5, Some("5"));
    assert_eq!(rating(&h), 5);
    // The card is another matter.
    h.app.offer_update_for_test("Local Photo 99.0.0");
    frames(&mut h, 3);
    press(&mut h, Key::Num1, Some("1"));
    assert_eq!(rating(&h), 5, "under the card");
}

/// Another modal, drawn by code that knows nothing of the app's own list of them.
#[test]
fn no_key_reaches_the_photos_under_any_modal() {
    let mut app = demo();
    let id = select_first(&mut app);
    app.run("photo.rate", json!({"rating": 3})).unwrap();
    let ctx = egui::Context::default();
    let rating = |app: &LocalPhotoApp| app.session.catalog.photo(id).unwrap().rating;
    let pass = |app: &mut LocalPhotoApp, modal: bool, key: Option<Key>| {
        let events = key.map(|key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        let mut out = ctx.run_ui(egui::RawInput { events: events.into_iter().collect(), ..Default::default() }, |ui| {
            crate::shortcuts::handle(app, ui.ctx());
            if modal {
                egui::Modal::new(egui::Id::unique("another")).show(ui.ctx(), |ui| ui.label("Another"));
            }
        });
        out.textures_delta.clear();
    };
    pass(&mut app, true, None);
    pass(&mut app, true, Some(Key::Num5));
    assert_eq!(rating(&app), 3);
    pass(&mut app, false, None);
    pass(&mut app, false, None);
    pass(&mut app, false, Some(Key::Num5));
    assert_eq!(rating(&app), 5, "without it the key does");
}

/// Text typed when the card comes up stays in its field, and what is typed at the card goes nowhere.
#[test]
fn text_typed_under_the_card_reaches_no_field() {
    let mut h = window(demo());
    let ask = |h: &mut Headless, method: &str, params: Value| assert_eq!(h.request(method, params, T)["ok"], true, "{method}");
    ask(&mut h, "ui.clickWidget", json!({"id": "field:search"}));
    ask(&mut h, "ui.text", json!({"text": "lake"}));
    frames(&mut h, 2);
    h.app.offer_update_for_test("Local Photo 99.0.0");
    frames(&mut h, 3);
    h.events.push(Event::Text("zz".into()));
    frames(&mut h, 2);
    assert_eq!(h.app.ui.search, "lake");
}
