//! Whose the text of a field is: typed on one photo, it never reaches another, nor all the selected ones, and
//! Ctrl+Z in a field never brings in the text of the item before.

use std::time::Duration;

use localphoto_catalog::{Op, PhotoId};
use localphoto_engine::Session;
use serde_json::{Value, json};

use crate::headless::Headless;
use crate::state::{Dialog, RightPanel, ViewMode};
use crate::{LocalPhotoApp, Services};

const T: Duration = Duration::from_secs(20);
const SETTLE: Duration = Duration::from_secs(120);

/// The demo with its first photo in the loupe beside `right`, and its first two photos.
fn two_photos(right: RightPanel) -> (Headless, [u64; 2]) {
    let mut app = LocalPhotoApp::new(Session::with_demo(), Services { png: None, ..Default::default() });
    let photos = app.session.visible_cloned();
    let ids = [photos[0].0, photos[1].0];
    (app.ui.view, app.ui.right) = (ViewMode::Detail, right);
    // (tall enough for the panel to show every field without scrolling)
    let mut h = Headless::new(app, [1300.0, 1900.0], 1.0);
    show(&mut h, ids[0]);
    (h, ids)
}

fn ask(h: &mut Headless, method: &str, params: Value) {
    let r = h.request(method, params.clone(), T);
    assert_eq!(r["ok"], true, "{method} {params}: {r}");
    h.step();
    h.step();
}

fn show(h: &mut Headless, id: u64) {
    ask(h, "engine.execute", json!({"command": "library.select", "params": {"ids": [id], "active": id}}));
    assert!(h.settle(SETTLE));
}

/// `id`'s metadata, as `photo.setMeta` names it.
fn meta(h: &Headless, id: u64) -> localphoto_catalog::Meta {
    h.app.session.catalog.photo(PhotoId(id)).unwrap().meta.clone()
}

/// Replaces the text of the field that has the keyboard.
fn retype(h: &mut Headless, text: &str) {
    ask(h, "ui.key", json!({"key": "A", "cmd": true}));
    ask(h, "ui.text", json!({"text": text}));
}

fn undo(h: &mut Headless) {
    ask(h, "ui.key", json!({"key": "Z", "cmd": true}));
}

type Read = fn(&localphoto_catalog::Meta) -> &str;

const FIELDS: [(&str, Read); 5] =
    [("title", |m| &m.title), ("caption", |m| &m.caption), ("altText", |m| &m.alt_text), ("creator", |m| &m.creator), ("city", |m| &m.city)];

/// The photo changes under a field that keeps the keyboard, as an arrow of the filmstrip or a client of the control
/// channel changes it: the text is the first photo's, and only its.
#[test]
fn what_is_typed_on_one_photo_is_never_the_next_ones() {
    for (key, read) in FIELDS {
        let (mut h, [first, second]) = two_photos(RightPanel::Info);
        ask(&mut h, "engine.execute", json!({"command": "photo.setMeta", "params": {"ids": [second], key: "Second"}}));
        ask(&mut h, "ui.clickWidget", json!({"id": format!("field:{key}")}));
        retype(&mut h, "Harbour");
        show(&mut h, second);
        ask(&mut h, "ui.key", json!({"key": "Tab"}));
        assert_eq!((read(&meta(&h, first)), read(&meta(&h, second))), ("Harbour", "Second"), "{key}");
        // In the same field, now the second photo's, there is nothing of the first to go back to.
        ask(&mut h, "ui.clickWidget", json!({"id": format!("field:{key}")}));
        undo(&mut h);
        ask(&mut h, "ui.key", json!({"key": "Tab"}));
        assert_eq!((read(&meta(&h, first)), read(&meta(&h, second))), ("Harbour", "Second"), "{key}: undone into the wrong photo");
    }
}

/// The panel goes in the middle of an edit: the text is saved where it began, not lost and not kept for the photo
/// shown when the panel is back.
#[test]
fn text_whose_panel_closes_is_saved_to_its_photo() {
    let (mut h, [first, second]) = two_photos(RightPanel::Info);
    ask(&mut h, "engine.execute", json!({"command": "photo.setMeta", "params": {"ids": [second], "title": "Second"}}));
    ask(&mut h, "ui.clickWidget", json!({"id": "field:title"}));
    retype(&mut h, "Harbour");
    h.app.ui.right = RightPanel::None;
    show(&mut h, second);
    h.app.ui.right = RightPanel::Info;
    assert!(h.settle(SETTLE));
    ask(&mut h, "ui.clickWidget", json!({"id": "field:title"}));
    ask(&mut h, "ui.key", json!({"key": "Tab"}));
    assert_eq!((meta(&h, first).title, meta(&h, second).title), ("Harbour".into(), "Second".into()));
}

/// Two faces in one photo, and one in the next.
#[test]
fn a_face_name_is_the_face_it_was_typed_for() {
    let (mut h, [first, second]) = two_photos(RightPanel::None);
    let face = |x0: f64| localphoto_meta::Region {
        rect: localphoto_geom::Rect { x0, y0: 0.2, x1: x0 + 0.2, y1: 0.6 },
        kind: localphoto_meta::RegionKind::Face,
        name: None,
        description: None,
    };
    for (id, regions) in [(first, vec![face(0.2), face(0.6)]), (second, vec![face(0.2)])] {
        let meta = Box::new(localphoto_catalog::Meta { regions, ..meta(&h, id) });
        h.app.session.commit("setup", Op::SetMeta { id: PhotoId(id), meta }).unwrap();
    }
    let edit = |index| Some(crate::state::NameEdit { photo: first, index, text: String::new(), fresh: true });
    let typed = |h: &Headless| h.app.ui.name_edit.as_ref().map(|e| (e.index, e.text.clone()));
    let names = |h: &Headless, id| meta(h, id).regions.into_iter().map(|r| r.name).collect::<Vec<_>>();
    h.app.ui.name_edit = edit(0);
    h.settle(SETTLE);
    ask(&mut h, "ui.text", json!({"text": "Ann"}));
    assert_eq!(typed(&h), Some((0, "Ann".into())));
    // (what is typed becomes a step of the undo after a second without a change)
    for _ in 0..90 {
        h.step();
    }
    // The box of the other face, with the keyboard still in the field: its undo is its own.
    h.app.ui.name_edit = edit(1);
    h.step();
    h.step();
    undo(&mut h);
    assert_eq!(typed(&h), Some((1, String::new())), "the name typed for the other face came in");
    ask(&mut h, "ui.text", json!({"text": "Bob"}));
    // The next photo has a face of the same number.
    show(&mut h, second);
    ask(&mut h, "ui.key", json!({"key": "Enter"}));
    assert_eq!(typed(&h), None);
    assert_eq!((names(&h, first), names(&h, second)), (vec![None, None], vec![None]));
}

/// The box adds keywords: it writes nothing by itself, and Return gives them to the photos selected then.
#[test]
fn keywords_being_typed_go_nowhere_until_return() {
    let (mut h, [first, second]) = two_photos(RightPanel::Keywords);
    let before = [meta(&h, first).keywords, meta(&h, second).keywords];
    ask(&mut h, "ui.clickWidget", json!({"id": "field:keyword"}));
    ask(&mut h, "ui.text", json!({"text": "harbour"}));
    show(&mut h, second);
    ask(&mut h, "ui.key", json!({"key": "Tab"}));
    assert_eq!([meta(&h, first).keywords, meta(&h, second).keywords], before);
    ask(&mut h, "ui.clickWidget", json!({"id": "field:keyword"}));
    ask(&mut h, "ui.key", json!({"key": "Enter"}));
    assert_eq!(meta(&h, first).keywords, before[0]);
    assert!(meta(&h, second).keywords.iter().any(|k| k.eq_ignore_ascii_case("harbour")), "{:?}", meta(&h, second).keywords);
}

/// Masks are numbered per photo: the first one of each has the same number.
#[test]
fn a_mask_name_is_not_given_to_the_next_photos_mask() {
    let (mut h, [first, second]) = two_photos(RightPanel::Masking);
    let masks = |h: &Headless, id| h.app.session.develop_of(PhotoId(id)).unwrap().masks.clone();
    for id in [second, first] {
        show(&mut h, id);
        ask(&mut h, "engine.execute", json!({"command": "mask.add", "params": {"kind": "linear"}}));
    }
    h.settle(SETTLE);
    let (own, others) = (masks(&h, first)[0].clone(), masks(&h, second)[0].clone());
    assert_eq!(own.id, others.id, "or the test proves nothing");
    for (component, field) in [(None, format!("maskRename:{}", own.id)), (Some(0), "componentRename:0".into())] {
        // Return leaves the panel, and the components are the selected mask's.
        h.app.ui.right = RightPanel::Masking;
        ask(&mut h, "engine.execute", json!({"command": "mask.select", "params": {"id": own.id}}));
        h.app.ui.renaming_mask = Some(crate::state::MaskRename { photo: PhotoId(first), mask: own.id, component, text: "Sky".into() });
        h.step();
        h.step();
        assert!(h.app.widgets.iter().any(|(id, _)| *id == field), "{field} is not open");
        show(&mut h, second);
        ask(&mut h, "ui.key", json!({"key": "Enter"}));
        assert!(h.app.ui.renaming_mask.is_none(), "{component:?}");
        assert_eq!(
            (masks(&h, second)[0].name.clone(), masks(&h, second)[0].components[0].name.clone()),
            (others.name.clone(), None),
            "{component:?}"
        );
        show(&mut h, first);
    }
    // On its own photo the name is saved, also when the app closes before the field is left.
    h.app.ui.renaming_mask = Some(crate::state::MaskRename { photo: PhotoId(first), mask: own.id, component: None, text: "Sky".into() });
    h.step();
    assert!(crate::panels::notices::may_close(&mut h.app));
    assert_eq!(masks(&h, first)[0].name, "Sky");
    // The photo changes, and the app closes before the panel is drawn again.
    h.app.ui.renaming_mask = Some(crate::state::MaskRename { photo: PhotoId(first), mask: own.id, component: None, text: "Sea".into() });
    h.step();
    h.app.run("library.select", json!({"ids": [second], "active": second})).unwrap();
    assert!(h.app.ui.renaming_mask.is_some(), "or the test proves nothing");
    assert!(crate::panels::notices::may_close(&mut h.app));
    assert_eq!(masks(&h, second)[0].name, others.name);
}

/// The field of a component without a name begins with what it is ("Linear Gradient"), and leaving it like that gives
/// it no name.
#[test]
fn a_component_left_as_it_was_gets_no_name() {
    let (mut h, [first, _]) = two_photos(RightPanel::Masking);
    ask(&mut h, "engine.execute", json!({"command": "mask.add", "params": {"kind": "linear"}}));
    h.settle(SETTLE);
    let name = |h: &Headless| h.app.session.develop_of(PhotoId(first)).unwrap().masks[0].components[0].name.clone();
    let undo = h.app.session.undo.len();
    ask(&mut h, "ui.clickWidget", json!({"id": "component:0", "count": 2}));
    h.step();
    assert!(h.app.ui.renaming_mask.as_ref().is_some_and(|r| !r.text.is_empty()), "the field opens with what the list shows");
    ask(&mut h, "ui.key", json!({"key": "Enter"}));
    assert!(h.app.ui.renaming_mask.is_none());
    assert_eq!((name(&h), h.app.session.undo.len()), (None, undo));
    // Changed, it is a name. (Half a second of frames first, or egui counts four clicks in one burst.)
    for _ in 0..30 {
        h.step();
    }
    ask(&mut h, "ui.clickWidget", json!({"id": "component:0", "count": 2}));
    h.step();
    ask(&mut h, "ui.text", json!({"text": " 2"}));
    ask(&mut h, "ui.key", json!({"key": "Enter"}));
    assert!(name(&h).is_some_and(|n| n.contains('2')), "{:?}", name(&h));
}

/// The dialog names its album: another one opened in its place, with the keyboard still in the field, is renamed to
/// what is typed there and can't be undone into the first one's text.
#[test]
fn an_album_name_is_the_album_it_was_typed_for() {
    let (mut h, _) = two_photos(RightPanel::None);
    for name in ["One", "Two"] {
        ask(&mut h, "engine.execute", json!({"command": "album.create", "params": {"name": name}}));
    }
    let album = |h: &Headless, name: &str| h.app.session.catalog.albums().find(|a| a.name == name).map(|a| a.id.0);
    let (one, two) = (album(&h, "One").unwrap(), album(&h, "Two").unwrap());
    h.app.ui.dialog = Some(Dialog::RenameAlbum { id: one, name: "One".into() });
    h.settle(SETTLE);
    ask(&mut h, "ui.text", json!({"text": "Harbour"}));
    h.app.ui.dialog = None;
    h.settle(SETTLE);
    h.app.ui.dialog = Some(Dialog::RenameAlbum { id: two, name: "Two".into() });
    h.settle(SETTLE);
    undo(&mut h);
    ask(&mut h, "ui.key", json!({"key": "Enter"}));
    assert_eq!((album(&h, "One"), album(&h, "Two")), (Some(one), Some(two)), "the text of the album before came in");
}

/// A button that writes into a field is one step of its undo: Ctrl+Z takes back the tag, then what was typed.
#[test]
fn a_tag_put_in_a_template_is_one_undo_step() {
    let (mut h, _) = two_photos(RightPanel::None);
    let template = |h: &Headless| match &h.app.ui.dialog {
        Some(Dialog::Rename { template, .. }) => template.clone(),
        other => panic!("{other:?}"),
    };
    h.app.ui.dialog = Some(Dialog::Rename { template: "Trip".into(), start: 1 });
    h.settle(SETTLE);
    ask(&mut h, "ui.clickWidget", json!({"id": "field:renameTemplate"}));
    ask(&mut h, "ui.key", json!({"key": "End"}));
    ask(&mut h, "ui.text", json!({"text": "-x"}));
    ask(&mut h, "ui.clickWidget", json!({"id": "button:renameTemplateTags"}));
    ask(&mut h, "ui.clickWidget", json!({"id": "button:renameTemplateTag-0"}));
    let tag = localphoto_engine::rename::TOKENS[0].tag;
    assert_eq!(template(&h), format!("Trip-x{tag}"));
    undo(&mut h);
    assert_eq!(template(&h), "Trip-x", "the tag alone is taken back");
    undo(&mut h);
    assert_eq!(template(&h), "Trip");
    // A preset replaces the whole template, and is taken back too.
    ask(&mut h, "ui.clickWidget", json!({"id": "button:renamePreset-1"}));
    assert_eq!(template(&h), "{date}_{name}");
    ask(&mut h, "ui.clickWidget", json!({"id": "field:renameTemplate"}));
    undo(&mut h);
    assert_eq!(template(&h), "Trip");
}
