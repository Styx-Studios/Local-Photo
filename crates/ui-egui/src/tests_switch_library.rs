//! Switching libraries must not leave the old library's sidebar numbers, keyword tree or date
//! groups on screen. A library loaded from disk starts at catalog revision 0, and so does a brand
//! new empty one, so caches keyed on the revision alone would see "nothing changed".

use serde_json::json;

use crate::{LocalPhotoApp, Services};

#[test]
fn opening_another_library_drops_the_old_librarys_cached_panels() {
    let dir = localphoto_testkit::scratch("lc-ui-switchlib");
    let _ = std::fs::remove_dir_all(&dir);
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();

    // library A with photos, reopened from disk (as at launch)
    let mut session = localphoto_engine::Session::new().with_fs();
    session.open_library(&a, true).unwrap();
    session.close_library().unwrap();
    session.open_library(&a, false).unwrap();
    assert!(!session.catalog.is_empty());

    let mut app = LocalPhotoApp::new(session, Services::default());
    let (cat, caches) = (&app.session.catalog, &mut app.caches);
    assert!(caches.counts(cat).total > 0);
    assert!(!caches.keyword_tree(cat).is_empty());
    assert!(!caches.date_groups(cat).is_empty());

    // the grid's own list is cached too
    assert!(!app.session.visible().is_empty());

    app.run("app.openLibrary", json!({"path": b.to_string_lossy()})).unwrap();
    assert!(app.session.catalog.is_empty(), "library B is empty");
    let (cat, caches) = (&app.session.catalog, &mut app.caches);
    assert_eq!(caches.counts(cat).total, 0, "All Photos count");
    assert_eq!(caches.counts(cat).picks, 0);
    assert!(caches.keyword_tree(cat).is_empty(), "keywords");
    assert!(caches.date_groups(cat).is_empty(), "By Date");
    assert!(app.session.visible().is_empty(), "grid");

    let _ = std::fs::remove_dir_all(&dir);
}

fn temp(tag: &str) -> std::path::PathBuf {
    let dir = localphoto_testkit::scratch(&format!("lc-ui-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn app_in(dir: &std::path::Path) -> LocalPhotoApp {
    let mut session = localphoto_engine::Session::new().with_fs();
    session.open_library(dir.join("first"), false).unwrap();
    LocalPhotoApp::new(session, Services::default())
}

#[test]
fn switching_libraries_dismisses_the_previous_lightroom_result() {
    let dir = temp("switch-lightroom-result");
    let mut app = app_in(&dir);
    let result = || crate::state::Dialog::LightroomResult {
        summary: "Imported into first".into(),
        library: Some(dir.join("first").to_string_lossy().into_owned()),
        details: Vec::new(),
        first: Some(1),
    };
    app.ui.dialog = Some(result());
    app.lightroom_result = Some(result());
    app.lightroom_last = Some(json!({"imported": 1}));
    app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Second"})).unwrap();
    assert!(app.ui.dialog.is_none(), "the old destination and photo ID must not act on the new library");
    assert!(app.lightroom_result.is_none());
    assert!(app.lightroom_last.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// Photo IDs are local to a library: the brief info overlay's last photo is forgotten, so a photo
/// in the new library with the same ID shows the info again.
#[test]
fn switching_libraries_restarts_the_brief_info_overlay() {
    let dir = temp("switch-brief-info");
    let mut app = app_in(&dir);
    app.ui.brief_info = crate::state::BriefInfo { photo: Some(localphoto_catalog::PhotoId(1)), since: 5.0, shown: true };
    app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Second"})).unwrap();
    assert_eq!(app.ui.brief_info, crate::state::BriefInfo::default());
    let _ = std::fs::remove_dir_all(dir);
}

/// Two libraries on disk with the demo photos, the first one open, and the number of its first photo, which is also
/// a photo of the second.
fn two_libraries(dir: &std::path::Path) -> (LocalPhotoApp, String, u64) {
    let (first, second) = (dir.join("first"), dir.join("second"));
    let mut session = localphoto_engine::Session::new().with_fs();
    session.open_library(&second, true).unwrap();
    let id = session.visible_cloned()[0];
    session.close_library().unwrap();
    session.open_library(&first, true).unwrap();
    assert!(session.catalog.photo(id).is_some(), "both number their photos alike");
    (LocalPhotoApp::new(session, Services { png: None, ..Default::default() }), second.to_string_lossy().into_owned(), id.0)
}

/// A title is being typed in one library when another opens, as a client of the control channel can open it.
#[test]
fn what_is_typed_stays_in_the_library_it_was_typed_in() {
    const T: std::time::Duration = std::time::Duration::from_secs(120);
    let dir = temp("switch-open-field");
    let (mut app, second, id) = two_libraries(&dir);
    app.run("library.select", json!({"ids": [id], "active": id})).unwrap();
    (app.ui.view, app.ui.right) = (crate::state::ViewMode::Detail, crate::state::RightPanel::Info);
    let mut h = crate::headless::Headless::new(app, [1300.0, 1900.0], 1.0);
    let ask = |h: &mut crate::headless::Headless, method: &str, params: serde_json::Value| {
        let r = h.request(method, params, T);
        assert_eq!(r["ok"], true, "{method}: {r}");
        assert!(h.settle(T));
    };
    let title = |h: &crate::headless::Headless| h.app.session.catalog.photo(localphoto_catalog::PhotoId(id)).unwrap().meta.title.clone();
    let open = |h: &mut crate::headless::Headless, path: &str| {
        ask(h, "engine.execute", json!({"command": "app.openLibrary", "params": {"path": path}}));
        ask(h, "engine.execute", json!({"command": "library.select", "params": {"ids": [id], "active": id}}));
    };
    assert!(h.settle(T));
    let demo = title(&h);
    ask(&mut h, "ui.clickWidget", json!({"id": "field:title"}));
    ask(&mut h, "ui.key", json!({"key": "A", "cmd": true}));
    ask(&mut h, "ui.text", json!({"text": "Harbour"}));
    assert_eq!(title(&h), demo, "still being typed");
    open(&mut h, &second);
    // The keyboard is nobody's now: neither this nor leaving the field writes on the photo of the same number.
    ask(&mut h, "ui.text", json!({"text": " and more"}));
    ask(&mut h, "ui.key", json!({"key": "Tab"}));
    assert_eq!(title(&h), demo, "the other library's photo");
    open(&mut h, &dir.join("first").to_string_lossy());
    assert_eq!(title(&h), "Harbour", "saved where it was typed");
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// Faces, albums, masks and questions the interface knows by a number of the library just left.
#[test]
fn switching_libraries_forgets_what_goes_by_a_number() {
    use crate::state::{Dialog, MaskRename, NameEdit};
    let dir = temp("switch-numbers");
    let (mut app, second, id) = two_libraries(&dir);
    app.ui.renaming_mask = Some(MaskRename { photo: localphoto_catalog::PhotoId(id), mask: 1, component: None, text: "Sky".into() });
    app.ui.name_edit = Some(NameEdit { photo: id, text: "Ann".into(), ..Default::default() });
    app.ui.person_from = Some((None, id));
    app.ui.dismissed_faces.insert((id, 0));
    app.ui.unnamed_selected.insert((id, 0));
    app.ui.external_edits.push(id);
    app.ui.dialog = Some(Dialog::RenameAlbum { id: 1, name: "Prints".into() });
    app.gesture = Some(crate::panels::detail::Gesture::Spot { points: Vec::new() });
    // A merge ends by stacking photos by number: the library waits for it.
    app.merge.batch.push_back(vec![localphoto_catalog::PhotoId(id)]);
    assert!(app.run("app.openLibrary", json!({"path": second})).unwrap_err().contains("merge"));
    assert!(app.ui.name_edit.is_some() && app.ui.dialog.is_some(), "nothing changed");
    app.merge.batch.clear();
    app.run("app.openLibrary", json!({"path": second})).unwrap();
    assert!(app.ui.renaming_mask.is_none() && app.ui.name_edit.is_none() && app.ui.person_from.is_none());
    assert!(app.ui.dismissed_faces.is_empty() && app.ui.unnamed_selected.is_empty() && app.ui.external_edits.is_empty());
    assert!(app.ui.dialog.is_none() && app.gesture.is_none());
    let first = dir.join("first").to_string_lossy().into_owned();
    let known = [
        Dialog::DeleteKeyword { keyword: "Harbour".into(), count: 3 },
        Dialog::RemoveFolder { path: "photos".into(), name: "photos".into(), count: 3, disk: false },
        Dialog::SynchronizeFolder {
            path: "photos".into(),
            name: "photos".into(),
            disk: false,
            counts: None,
            import_new: true,
            relink_moved: true,
            remove_missing: true,
            read_metadata: false,
        },
        Dialog::RenameKeyword { from: "Harbour".into(), to: "Port".into() },
        Dialog::MoveKeyword { keyword: "Harbour".into(), parent: None },
        Dialog::MergeKeywords { from: vec!["Harbour".into()], into: "Port".into() },
        Dialog::RenamePerson { from: "Ann".into(), to: "Anna".into(), merge: false },
        crate::panels::keyword_list::edit_dialog(&app, "Harbour"),
        crate::panels::keyword_list::create_dialog_inside(&app, Some("Harbour".into())),
        Dialog::KeywordSet { replaces: Some("Weddings".into()), name: "Weddings".into(), slots: Vec::new(), as_new: false },
        Dialog::ManageEffects {
            search: String::new(),
            selected: vec!["Soft Glow".into()],
            rename: None,
            confirm_delete: false,
            new_group: String::new(),
        },
        Dialog::DeleteEffects { names: vec!["Glow".into()] },
        Dialog::LabelNames { names: vec!["To print".into()], save_as: String::new() },
        Dialog::CaptureTime { mode: "set".into(), time: "2026-01-01T10:00:00".into(), days: 0, hours: 0, minutes: 0, zone: 0.0 },
        Dialog::AllMetadata { title: "one.png".into(), rows: json!([]), search: String::new() },
        Dialog::Merge { opts: crate::merge::MergeDialog::default() },
        Dialog::ConfirmDelete { count: 1 },
        Dialog::NewAlbum { name: String::new(), folder: false, parent: Some(1), include_selected: false },
        Dialog::NewSmartAlbum { name: String::new(), parent: Some(1) },
        Dialog::SmartRules { id: Some(1), name: "Best".into(), rules: Default::default(), parent: None },
        Dialog::SmartRules { id: None, name: "Best".into(), rules: Default::default(), parent: Some(1) },
        Dialog::TextPrompt {
            title: "Rename Version".into(),
            hint: String::new(),
            value: "Print".into(),
            command: "version.rename".into(),
            params: json!({"id": 1}),
            key: "name".into(),
        },
    ];
    let mut libraries = [&first, &second].into_iter().cycle();
    for dialog in known {
        app.ui.dialog = Some(dialog.clone());
        app.run("app.openLibrary", json!({"path": libraries.next()})).unwrap();
        assert_eq!(app.ui.dialog, None, "{dialog:?}");
    }
    // A dialog that names nothing of the library stays.
    let unnamed = [
        Dialog::About,
        crate::panels::keyword_list::create_dialog_inside(&app, None),
        Dialog::KeywordSet { replaces: None, name: "Weddings".into(), slots: Vec::new(), as_new: false },
        Dialog::SaveEffect { name: "Glow".into(), group: String::new(), fields: Vec::new(), amount: true, brush: false },
    ];
    for dialog in unnamed {
        app.ui.dialog = Some(dialog.clone());
        app.run("app.openLibrary", json!({"path": libraries.next()})).unwrap();
        assert_eq!(app.ui.dialog, Some(dialog));
    }
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

/// The library in `dir/lib`, and its photo (`dir/files/one.png`), whose XMP sidecar waits to be written.
fn a_sidecar_waits(dir: &std::path::Path) -> (LocalPhotoApp, u64) {
    let (mut app, id) = crate::tests_recheck::app_with_stale_photo(dir);
    app.run("library.xmpPreferences", json!({"autoWrite": true})).unwrap();
    app.session.defer_sidecars = true;
    app.run("photo.rate", json!({"ids": [id.0], "rating": 4})).unwrap();
    app.session.defer_sidecars = false;
    assert_eq!(app.session.unsaved_sidecars(), 1);
    app.ui.toast = None;
    (app, id.0)
}

/// A library that passes every check and then doesn't open.
fn damaged_library(dir: &std::path::Path) -> String {
    let damaged = dir.join("damaged");
    std::fs::create_dir_all(&damaged).unwrap();
    std::fs::write(damaged.join(localphoto_catalog::journal::SNAPSHOT), "not a catalog").unwrap();
    damaged.to_string_lossy().into_owned()
}

/// The other library passes every check and then doesn't open. The one open before is opened again, with what it had
/// and no file of it says.
#[test]
fn a_switch_that_fails_gives_back_what_waited() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = temp("switch-fails");
    let (mut app, _) = a_sidecar_waits(&dir);
    let online = std::sync::Arc::new(AtomicBool::new(false));
    let there = online.clone();
    app.session.media.availability.set_probe(std::sync::Arc::new(move |_| there.load(Ordering::SeqCst)));
    let album = app.run("album.create", json!({"name": "Prints"})).unwrap()["id"].as_u64().unwrap();
    app.run("album.setTarget", json!({"id": album})).unwrap();
    app.session.auto_import_seen.insert("tried.png".into(), 7);
    let e = app.run("app.openLibrary", json!({"path": damaged_library(&dir)})).unwrap_err();
    assert!(e.contains(localphoto_catalog::journal::SNAPSHOT) && !e.contains("reopening"), "{e}");
    assert!(app.session.library.as_ref().unwrap().dir.ends_with("lib"), "the current library stays");
    assert_eq!((app.session.unsaved_sidecars(), app.session.target_album.map(|a| a.0)), (1, Some(album)));
    assert_eq!(app.session.auto_import_seen.get("tried.png"), Some(&7));
    online.store(true, Ordering::SeqCst);
    assert_eq!(app.session.retry_unsaved_sidecars(), 1);
    assert!(dir.join("files/one.xmp").is_file());
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

/// A file the window never asked about is asked about before its library closes.
#[test]
fn the_last_sidecars_of_a_library_are_written_before_the_next_opens() {
    let dir = temp("switch-last-sidecars");
    let (mut app, _) = a_sidecar_waits(&dir);
    app.session.media.availability.run_in_background(std::sync::Arc::new(|| {}));
    app.run("app.openLibrary", json!({"path": dir.join("next").to_string_lossy()})).unwrap();
    assert!(dir.join("files/one.xmp").is_file());
    assert!(app.ui.toast.is_none(), "nothing to say: {:?}", app.ui.toast);
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

/// Their folder is offline and the library closes: said once, and not that they were written.
#[test]
fn sidecars_a_closed_library_could_not_write_are_told() {
    let dir = temp("switch-unwritten-sidecars");
    let (mut app, _) = a_sidecar_waits(&dir);
    app.session.media.availability.set_probe(std::sync::Arc::new(|_| false));
    let mut h = crate::headless::Headless::new(app, [1200.0, 800.0], 1.0);
    h.step();
    assert_eq!(h.app.ui.sidecars_waiting, 1);
    h.app.run("app.openLibrary", json!({"path": dir.join("next").to_string_lossy()})).unwrap();
    h.step();
    let said = h.app.ui.toast.as_ref().map(|(text, _, _)| text.clone()).unwrap_or_default();
    assert!(said.contains("of the library just closed"), "{said:?}");
    assert!(!dir.join("files/one.xmp").exists());
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// The buttons in Settings say why the library can't be switched now.
#[test]
fn a_switch_refused_in_settings_says_why() {
    const T: std::time::Duration = std::time::Duration::from_secs(120);
    let services = Services { pick_folder: Some(Box::new(|| None)), ..Default::default() };
    let app = LocalPhotoApp::new(localphoto_engine::Session::with_demo(), services);
    let mut h = crate::headless::Headless::new(app, [1300.0, 1000.0], 1.0);
    let r = h.request("engine.execute", json!({"command": "app.settings", "params": {"tab": "general"}}), T);
    assert_eq!(r["ok"], true, "{r}");
    assert!(h.settle(T));
    h.app.merge.batch.push_back(Vec::new());
    for button in ["button:settingsOpenLibrary", "button:settingsNewLibrary"] {
        h.app.ui.toast = None;
        let r = h.request("ui.clickWidget", json!({"id": button}), T);
        assert_eq!(r["ok"], true, "{button}: {r}");
        assert!(h.step_until(T, |h| h.app.ui.toast.is_some()), "{button}: nothing was said");
        let said = h.app.ui.toast.as_ref().map(|(text, _, _)| text.clone()).unwrap_or_default();
        assert!(said.contains("wait for the merge"), "{button}: {said}");
    }
    h.app.merge.batch.clear();
}

/// Locate Missing File… asks in one library, and the file is chosen in another with a photo of the same number.
#[test]
fn a_file_chosen_for_the_last_library_is_not_given_to_a_photo_of_this_one() {
    let dir = temp("switch-locate");
    let (mut other, id) = crate::tests_recheck::app_with_stale_photo(&dir.join("two"));
    other.session.close_library().unwrap();
    drop(other);
    let (mut app, same) = crate::tests_recheck::app_with_stale_photo(&dir.join("one"));
    assert_eq!(id, same, "both number their photos alike");
    app.run("library.select", json!({"ids": [id.0], "active": id.0})).unwrap();
    let (answer, chosen) = std::sync::mpsc::channel();
    let mut chosen = Some(chosen);
    app.services.picker = Some(Box::new(move |_| chosen.take().ok_or_else(|| "asked twice".to_string())));
    app.run("photo.locate", json!({})).unwrap();
    assert_eq!(app.pending_picks.len(), 1);
    app.run("app.openLibrary", json!({"path": dir.join("two/lib").to_string_lossy()})).unwrap();
    app.run("library.select", json!({"ids": [id.0], "active": id.0})).unwrap();
    let source = |app: &LocalPhotoApp| app.session.catalog.photo(id).unwrap().source.clone();
    let before = source(&app);
    answer.send(vec![dir.join("one/files/one.png").to_string_lossy().into_owned()]).unwrap();
    crate::pick::poll(&mut app, &egui::Context::default());
    assert_eq!(source(&app), before);
    let said = app.ui.toast.as_ref().map(|(text, _, _)| text.clone()).unwrap_or_default();
    assert!(said.contains("Another library was opened"), "{said:?}");
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

/// Another photo is selected while the dialog is up, and another library that doesn't open is tried: the file is for the
/// photo it was asked for.
#[test]
fn a_file_chosen_goes_to_the_photo_it_was_asked_for() {
    let dir = temp("locate-asked");
    let (mut app, asked) = crate::tests_recheck::app_with_stale_photo(&dir);
    let img = localphoto_raster::Rgba8::from_fn(16, 12, |x, y| [(y * 9) as u8, (x * 11) as u8, 200, 255]);
    let o = localphoto_engine::export::ExportOptions { format: localphoto_engine::export::ExportFormat::Png, ..Default::default() };
    std::fs::write(dir.join("files/two.png"), localphoto_engine::export::encode_image(&img, &o).unwrap()).unwrap();
    let r = app.session.execute("library.import", &json!({"paths": [dir.join("files/two.png").to_string_lossy()]})).unwrap();
    let other = localphoto_catalog::PhotoId(r["imported"][0].as_u64().unwrap());
    let moved = dir.join("moved.png");
    std::fs::copy(dir.join("files/one.png"), &moved).unwrap();
    app.run("library.select", json!({"ids": [asked.0], "active": asked.0})).unwrap();
    let (answer, chosen) = std::sync::mpsc::channel();
    let mut chosen = Some(chosen);
    app.services.picker = Some(Box::new(move |_| chosen.take().ok_or_else(|| "asked twice".to_string())));
    app.run("photo.locate", json!({})).unwrap();
    app.run("app.openLibrary", json!({"path": damaged_library(&dir)})).unwrap_err();
    app.run("library.select", json!({"ids": [other.0], "active": other.0})).unwrap();
    answer.send(vec![moved.to_string_lossy().into_owned()]).unwrap();
    app.ui.toast = None;
    crate::pick::poll(&mut app, &egui::Context::default());
    let file_of = |id: localphoto_catalog::PhotoId| match &app.session.catalog.photo(id).unwrap().source {
        localphoto_catalog::Source::File { path } => std::path::PathBuf::from(path),
        _ => std::path::PathBuf::new(),
    };
    assert_eq!(file_of(asked), moved, "{:?}", app.ui.toast);
    assert_eq!(file_of(other), dir.join("files/two.png"), "the one selected by then");
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
}

/// The watched folder of one library is being listed when another opens.
#[test]
fn the_watched_folder_of_the_last_library_is_not_listed_in_this_one() {
    const T: std::time::Duration = std::time::Duration::from_secs(120);
    let dir = temp("switch-auto-import");
    let watched = dir.join("watched");
    std::fs::create_dir_all(&watched).unwrap();
    std::fs::write(watched.join("one.jpg"), "a photo").unwrap();
    let folder = Some(watched.to_string_lossy().into_owned());
    let mut h = crate::headless::Headless::new(app_in(&dir), [1200.0, 800.0], 1.0);
    h.app.session.import_defaults.auto_folder = folder.clone();
    assert!(h.step_until(T, |h| h.app.tasks.is_running("Auto Import")));
    h.app.run("app.openLibrary", json!({"path": dir.join("next").to_string_lossy()})).unwrap();
    // It watches the same folder, and has asked for nothing yet.
    h.app.session.import_defaults.auto_folder = folder;
    h.app.ui.auto_import_at = f64::INFINITY;
    assert!(h.step_until(T, |h| !h.app.tasks.is_running("Auto Import")));
    assert!(h.app.session.auto_import_seen.is_empty(), "{:?}", h.app.session.auto_import_seen);
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

fn recent_submenu(app: &LocalPhotoApp) -> Vec<crate::menubar::MenuNode> {
    use crate::menubar::MenuNode;
    let bar = crate::menubar::menu_bar(app);
    let file = &bar.iter().find(|(t, _)| t == "File").unwrap().1;
    match file.iter().find(|n| matches!(n, MenuNode::Submenu { label, .. } if label == "Open Recent Library")) {
        Some(MenuNode::Submenu { children, .. }) => children.clone(),
        _ => panic!("no Open Recent Library submenu in {file:?}"),
    }
}

/// Issue #902: File ▸ New Library… creates a named library and opens it; it shows in the window
/// title and in Open Recent Library, newest first.
#[test]
fn new_library_creates_opens_and_is_remembered_and_named() {
    let dir = temp("newlib");
    let mut app = app_in(&dir);
    app.library_changed(&egui::Context::default());
    assert_eq!(app.window_title(), "Local Photo — first");

    let r = app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Client A"})).unwrap();
    assert_eq!(r["name"], "Client A");
    let a = dir.join("Client A");
    assert_eq!(app.session.library.as_ref().unwrap().dir, a);
    assert!(localphoto_engine::library::is_library(&a), "the catalog is written");
    assert_eq!(app.window_title(), "Local Photo — Client A");
    assert_eq!(app.ui.settings.library_path, a.to_string_lossy());

    // a second New Library at the same place is refused and the current one stays open
    let e = app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Client A"})).unwrap_err();
    assert!(e.contains("library here already"), "{e}");
    let e = app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "../x"})).unwrap_err();
    assert!(e.contains("library name"), "{e}");
    assert_eq!(app.session.library.as_ref().unwrap().dir, a);

    let list = app.run("app.recentLibraries", json!({})).unwrap();
    let names: Vec<_> = list.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["Client A", "first"]);
    assert_eq!(list[0]["open"], true);
    assert_eq!(list[1]["exists"], true);

    // Open Recent Library reopens "first"
    let items = recent_submenu(&app);
    let first = items
        .iter()
        .find_map(|n| match n {
            crate::menubar::MenuNode::Item { id, params, enabled, .. }
                if id == "app.openLibrary" && params["path"].as_str().is_some_and(|p| p.ends_with("first")) =>
            {
                assert!(*enabled);
                Some(params.clone())
            }
            _ => None,
        })
        .expect("first in Open Recent Library");
    app.run("app.openLibrary", first).unwrap();
    assert_eq!(app.window_title(), "Local Photo — first");
    let _ = std::fs::remove_dir_all(&dir);
}

/// From the menu, New Library… asks for a name (default prefilled), then where to put it.
#[test]
fn new_library_from_the_menu_asks_for_a_name_then_a_location() {
    let dir = temp("newlibprompt");
    let mut app = app_in(&dir);
    let loc = dir.to_string_lossy().into_owned();
    app.services.pick_folder = Some(Box::new(move || Some(loc.clone())));
    app.run("app.newLibrary", json!({})).unwrap();
    let Some(crate::state::Dialog::TextPrompt { value, command, key, .. }) = app.ui.dialog.as_mut() else {
        panic!("no name prompt: {:?}", app.ui.dialog)
    };
    assert_eq!(value, localphoto_engine::library::DEFAULT_NAME);
    assert_eq!((command.as_str(), key.as_str()), ("app.newLibrary", "name"));
    *value = "Wedding".into();
    // what the dialog's OK runs
    app.ui.dialog = None;
    app.run("app.newLibrary", json!({"name": "Wedding"})).unwrap();
    assert_eq!(app.session.library.as_ref().unwrap().dir, dir.join("Wedding"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A remembered library that's gone is greyed out in the menu; opening it anyway is an error that
/// keeps the current library open and drops it from the list. The list is capped.
#[test]
fn missing_recent_libraries_are_greyed_out_and_pruned_and_the_list_is_capped() {
    let dir = temp("recentlib");
    let mut app = app_in(&dir);
    let gone = dir.join("gone").to_string_lossy().into_owned();
    app.ui.settings.recent_libraries = vec![gone.clone()];
    // the menu takes what a background check found (issue #1290 review): let it answer first
    let ctx = egui::Context::default();
    crate::panels::library_problem::logic(&mut app, &ctx);
    assert!(crate::tasks::wait(&mut app, &ctx, std::time::Duration::from_secs(20)), "the check answered");
    let disabled = recent_submenu(&app)
        .iter()
        .any(|n| matches!(n, crate::menubar::MenuNode::Item { params, enabled: false, .. } if params["path"] == gone.as_str()));
    assert!(disabled, "missing library greyed out");
    let e = app.run("app.openLibrary", json!({"path": gone})).unwrap_err();
    assert!(e.contains("no longer there"), "{e}");
    assert!(!std::path::Path::new(&gone).exists(), "no empty library created in its place");
    assert!(app.ui.settings.recent_libraries.is_empty());
    assert!(app.session.library.as_ref().unwrap().dir.ends_with("first"));

    for i in 0..20 {
        crate::panels::settings::remember_library(&mut app.ui.settings.recent_libraries, &format!("/x/{i}"));
    }
    assert_eq!(app.ui.settings.recent_libraries.len(), crate::state::RECENT_LIBRARIES);
    assert_eq!(app.ui.settings.recent_libraries[0], "/x/19");
    app.run("app.clearRecentLibraries", json!({})).unwrap();
    assert!(app.ui.settings.recent_libraries.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reference_photo_ids_do_not_cross_library_boundaries() {
    let dir = temp("reference-switch");
    let (first, second) = (dir.join("first"), dir.join("second"));
    let mut session = localphoto_engine::Session::new().with_fs();
    session.open_library(&second, true).unwrap();
    let new_photo = session.visible_cloned()[0];
    session.close_library().unwrap();
    session.open_library(&first, true).unwrap();
    let old_reference = session.visible_cloned()[1];
    let mut app = LocalPhotoApp::new(session, Services::default());
    app.run("library.select", json!({"ids": [old_reference.0]})).unwrap();
    app.run("photo.setReference", json!({})).unwrap();
    app.run("view.reference", json!({})).unwrap();
    let held = localphoto_catalog::LibraryLock::acquire(&second, "another program").unwrap();
    assert!(app.run("app.openLibrary", json!({"path": second.to_string_lossy()})).is_err());
    assert_eq!(app.ui.reference, Some(old_reference.0), "a refused switch keeps the live pin");
    assert_eq!(app.ui.view, crate::state::ViewMode::Reference);
    drop(held);
    app.run("app.openLibrary", json!({"path": second.to_string_lossy()})).unwrap();
    assert!(app.session.catalog.photo(old_reference).is_some(), "the second library reuses this numeric ID");
    assert_eq!(app.ui.reference, None, "the first library's pin must not acquire a different photo");
    assert_eq!(app.ui.view, crate::state::ViewMode::PhotoGrid, "an empty Reference view is not left on screen");
    app.run("library.select", json!({"ids": [new_photo.0]})).unwrap();
    let r = app.run("view.reference", json!({})).unwrap();
    assert_eq!(r["reference"], new_photo.0);
    app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Empty"})).unwrap();
    assert_eq!(app.ui.reference, None, "New Library clears the old reference too");
    assert!(app.run("view.reference", json!({})).is_err(), "an empty library cannot pin a reference");
    assert_eq!(app.ui.reference, None);
    app.session.close_library().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A library another program has open is refused before the current one is closed: the current
/// library stays open with its photos, and the window title keeps its name.
#[test]
fn switching_to_a_locked_library_keeps_the_current_one_open() {
    let dir = temp("lockedlib");
    let mut app = app_in(&dir);
    app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "Other"})).unwrap();
    app.run("app.openLibrary", json!({"path": dir.join("first").to_string_lossy()})).unwrap();
    // "another program" holds Other's lock
    let other = dir.join("Other");
    let held = localphoto_catalog::LibraryLock::acquire(&other, "someone else").unwrap();
    let e = app.run("app.openLibrary", json!({"path": other.to_string_lossy()})).unwrap_err();
    assert!(e.contains("already open"), "{e}");
    assert!(app.session.library.as_ref().unwrap().dir.ends_with("first"), "the current library stays");
    assert!(app.session.library.as_ref().unwrap().on_disk);
    assert!(app.ui.settings.library_path.ends_with("first"));
    drop(held);
    app.run("app.openLibrary", json!({"path": other.to_string_lossy()})).unwrap();
    assert!(app.session.library.as_ref().unwrap().dir.ends_with("Other"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Library names that can't be folder names everywhere (Windows' reserved characters, a
/// trailing dot) are refused; spaces around a name are trimmed.
#[test]
fn library_names_must_work_as_folder_names_on_every_system() {
    let dir = temp("libnames");
    let mut app = app_in(&dir);
    for bad in ["a<b", "a>b", "a:b", "a\"b", "a/b", "a\\b", "a|b", "a?b", "a*b", "name.", "..", " ", "a\u{7}"] {
        let e = app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": bad})).unwrap_err();
        assert!(e.contains("library name"), "{bad:?}: {e}");
    }
    assert!(app.session.library.as_ref().unwrap().dir.ends_with("first"));
    app.run("app.newLibrary", json!({"path": dir.to_string_lossy(), "name": "  Trip 2026  "})).unwrap();
    assert_eq!(app.session.library.as_ref().unwrap().dir, dir.join("Trip 2026"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The web build's page title names the active photo (a host embedding the page reads it to know
/// which document a drop opened), with • while changes are not yet in storage (issue #2397).
#[test]
fn page_title_names_the_active_photo_and_unsaved_changes() {
    let mut app = LocalPhotoApp::new(localphoto_engine::Session::with_demo(), Services::default());
    let ids = app.session.visible_cloned();
    let name = |app: &LocalPhotoApp, id: localphoto_catalog::PhotoId| app.session.catalog.photo(id).unwrap().file_name.clone();
    app.run("library.select", json!({"ids": [ids[0].0]})).unwrap();
    assert_eq!(app.page_title(false), format!("{} — Local Photo", name(&app, ids[0])));
    assert_eq!(app.page_title(true), format!("{} • — Local Photo", name(&app, ids[0])));
    app.run("library.select", json!({"ids": [ids[1].0]})).unwrap();
    assert_eq!(app.page_title(false), format!("{} — Local Photo", name(&app, ids[1])));
    // no photo: the window title
    let empty = LocalPhotoApp::new(localphoto_engine::Session::new(), Services::default());
    assert!(empty.session.active().is_none());
    assert_eq!(empty.page_title(false), "Local Photo");
    assert_eq!(empty.page_title(true), "Local Photo •");
}
