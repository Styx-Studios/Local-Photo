//! Keyboard reach: with the whole app built in a harness, Tab stops at every enabled input widget of
//! each view, each side panel and each dialog (`craft_a11y::not_reached_by_tab`). A control that Tab
//! cannot reach, or a text field that keeps the focus for itself, fails the build.

use egui_kittest::Harness;

use crate::state::{Dialog, RightPanel, ViewMode};
use crate::{LocalPhotoApp, Services};

type Setup = Box<dyn Fn(&mut LocalPhotoApp)>;

fn demo_app() -> LocalPhotoApp {
    let mut session = localphoto_engine::Session::with_demo();
    session.selection.ids = session.catalog.photos().take(2).map(|p| p.id).collect();
    let mut app = LocalPhotoApp::new(session, Services { png: None, ..Default::default() });
    app.ui.left_panel = true;
    app.ui.view = ViewMode::PhotoGrid;
    app.ui.right = RightPanel::None;
    app
}

fn harness(app: LocalPhotoApp) -> Harness<'static, LocalPhotoApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1500.0, 950.0)).build_ui_state(
        |ui, app: &mut LocalPhotoApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(10);
    h
}

/// A screen to walk: its name, how to put the app in it, and the options for the walk.
fn reach_setups(model: &std::path::Path) -> Vec<(String, Setup, craft_a11y::Options)> {
    let default = craft_a11y::Options::default;
    let mut out: Vec<(String, Setup, craft_a11y::Options)> = Vec::new();
    for view in
        [ViewMode::PhotoGrid, ViewMode::SquareGrid, ViewMode::Detail, ViewMode::Compare, ViewMode::Survey, ViewMode::Reference, ViewMode::People]
    {
        out.push((format!("view {view:?}"), Box::new(move |app| app.ui.view = view), default()));
    }
    for right in [
        RightPanel::Edit,
        RightPanel::Profiles,
        RightPanel::Crop,
        RightPanel::Remove,
        RightPanel::Masking,
        RightPanel::RedEye,
        RightPanel::Versions,
        RightPanel::Activity,
        RightPanel::Keywords,
        RightPanel::Info,
    ] {
        out.push((
            format!("Detail with {right:?}"),
            Box::new(move |app| {
                app.ui.view = ViewMode::Detail;
                app.ui.right = right;
            }),
            default(),
        ));
    }
    out.push(("empty library".into(), Box::new(|app| app.session = localphoto_engine::Session::new()), default()));
    let model = model.to_string_lossy().into_owned();
    for command in [
        "app.settings",
        "app.shortcuts",
        "app.about",
        "app.systemInfo",
        "dialog.export",
        "dialog.copySettings",
        "dialog.pasteSettings",
        "dialog.createPreset",
        "dialog.rename",
        "dialog.newAlbum",
        "dialog.newFolder",
        "dialog.newSmartAlbum",
        "dialog.smartAlbum",
        "dialog.captureTime",
        "dialog.labelNames",
        "dialog.allMetadata",
        "dialog.saveMetadataPreset",
        "dialog.autoStack",
        "dialog.contactSheet",
        "dialog.slideshowExport",
        "dialog.cull",
        "dialog.manageMaskEffects",
        "dialog.faceModel",
    ] {
        let params = if command == "dialog.faceModel" { serde_json::json!({ "path": model }) } else { serde_json::json!({}) };
        out.push((
            command.to_string(),
            Box::new(move |app| {
                if let Err(e) = app.run(command, params.clone()) {
                    panic!("{command} does not open: {e}");
                }
            }),
            default(),
        ));
    }
    let dialogs: Vec<(&str, Dialog)> = vec![
        ("capture time, shift", Dialog::CaptureTime { mode: "shift".into(), time: String::new(), days: 0, hours: 1, minutes: 0, zone: 0.0 }),
        ("capture time, zone", Dialog::CaptureTime { mode: "zone".into(), time: String::new(), days: 0, hours: 0, minutes: 0, zone: 1.0 }),
        ("print", Dialog::Print),
        ("confirm delete", Dialog::ConfirmDelete { count: 2 }),
        ("rename album", Dialog::RenameAlbum { id: 1, name: "Trip".into() }),
        ("rename keyword", Dialog::RenameKeyword { from: "beach".into(), to: "sea".into() }),
        ("delete keyword", Dialog::DeleteKeyword { keyword: "beach".into(), count: 3 }),
        ("move keyword", Dialog::MoveKeyword { keyword: "beach".into(), parent: None }),
        ("merge keywords", Dialog::MergeKeywords { from: vec!["beach".into()], into: "sea".into() }),
        ("keyword set", Dialog::KeywordSet { replaces: None, name: "Trip".into(), slots: vec!["beach".into()], as_new: false }),
        ("delete effects", Dialog::DeleteEffects { names: vec!["Glow".into()] }),
        (
            "text prompt",
            Dialog::TextPrompt {
                title: "Rename".into(),
                hint: "Name".into(),
                value: "Mine".into(),
                command: "preset.rename".into(),
                params: serde_json::json!({}),
                key: "name".into(),
            },
        ),
    ];
    for (name, dialog) in dialogs {
        out.push((name.to_string(), Box::new(move |app| app.ui.dialog = Some(dialog.clone())), default()));
    }
    // The palette's results are a list reached with the arrow keys, as a menu is.
    out.push(("command palette".into(), Box::new(|app| app.palette.open()), default().without_composite_items()));
    out.push(("update prompt".into(), Box::new(|app| app.offer_update_for_test("Local Photo 99.0.0")), default()));
    out
}

/// The five stars of a rating row are one Tab stop (the current rating's star, or the first): the
/// arrow keys move the rating inside it (`rating.rs`), as in a radio group. The others are not
/// expected to take Tab.
fn is_roving_star(f: &craft_a11y::Finding) -> bool {
    f.role == egui::accesskit::Role::Button && f.problem == craft_a11y::Problem::NotReached && f.name.ends_with(" ★")
}

#[test]
fn tab_reaches_every_control() {
    // a face model file for the terms dialog
    let dir = std::env::temp_dir().join(format!("lp-reach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let model = dir.join("Mine.onnx");
    std::fs::write(&model, localphoto_faces::synthetic::tiny_embedder_model(512)).unwrap();

    let mut problems = Vec::new();
    for (name, setup, options) in reach_setups(&model) {
        // kittest's own check (a widget without an accessible name) panics: kept as a finding, so one
        // run lists every screen that has a problem
        let walked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut app = demo_app();
            setup(&mut app);
            let mut h = harness(app);
            h.run_steps(4);
            craft_a11y::not_reached_by_tab(&mut h, &options).into_iter().filter(|f| !is_roving_star(f)).map(|f| f.to_string()).collect::<Vec<_>>()
        }));
        match walked {
            Ok(findings) => problems.extend(findings.into_iter().map(|f| format!("{name}: {f}"))),
            Err(payload) => {
                let why = payload.downcast_ref::<String>().cloned().or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()));
                problems.push(format!("{name}: panicked: {}", why.unwrap_or_default()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(problems.is_empty(), "Tab does not reach: {problems:#?}");
}
