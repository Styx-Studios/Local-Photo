//! Software updates, background check at startup, and startup prompt modal.

use std::ffi::OsString;
use std::path::Path;

use serde_json::Value;

use crate::LocalPhotoApp;
use crate::state::AppSettings;

use craft_update::updater::{Action, Status, Updater};

/// What the app comes back as when an update starts it again. The control channel doesn't come back: its token
/// would have to be on the new command line. Nor do the files to import: they were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RestartAs {
    /// The library the settings name, as when the person opens it.
    #[default]
    Usual,
    /// It was started with `--library`, or `LOCALPHOTO_LIBRARY`: the one open now, which the settings may not name.
    SameLibrary,
    /// `--memory`, with its demo photos or not.
    Memory { demo: bool },
}

impl RestartAs {
    fn args(self, library: Option<&Path>) -> Vec<OsString> {
        match (self, library) {
            (Self::Memory { demo: true }, _) => vec!["--memory".into()],
            (Self::Memory { demo: false }, _) => vec!["--memory".into(), "--no-demo".into()],
            (Self::SameLibrary, Some(library)) => vec!["--library".into(), library.into()],
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Runtime {
    /// Only the desktop app has one ([`LocalPhotoApp::connect_updater`]): even idle it holds the window lock
    /// in the user's folders and calls off an update nothing waits for. Off in tests and in `localphoto-cli`.
    pub(crate) updater: Option<Updater>,
    restart: RestartAs,
    check_requested: bool,
    /// The updater had its first frame ([`tick`]).
    ticked: bool,
    /// The context of the last frame, to wake the UI when a check is queued from a menu callback.
    repaint: Option<egui::Context>,
    pub(crate) manual_window_open: bool,
    pub(crate) status_message: Option<String>,
}

impl LocalPhotoApp {
    /// Lets the app look for a newer release, when it starts (Settings ▸ General) and when asked, and install
    /// it; the updated app starts as `restart` says. Only the desktop app's `main` calls it.
    pub fn connect_updater(&mut self, restart: RestartAs) {
        self.updates_rt.updater = Some(Updater::new(&craft_update::suite::LOCALPHOTO, env!("CARGO_PKG_VERSION")));
        self.updates_rt.restart = restart;
    }

    /// Test only: a newer release is on offer, so the update prompt is up. The updater's files are in a folder
    /// of the test's own, and it asks nothing of the network.
    #[cfg(test)]
    pub(crate) fn offer_update_for_test(&mut self, name: &str) {
        let mut updater = updater_for_test();
        updater.offer_without_a_pause(release_for_test(name));
        assert!(updater.prompt_open(), "the update card is up");
        self.ui.settings.check_updates_at_startup = false;
        self.updates_rt.updater = Some(updater);
    }

    /// Test only: the check at start finds an update as soon as it runs.
    #[cfg(test)]
    pub(crate) fn find_update_for_test(&mut self) {
        let source: craft_update::updater::CheckSource = std::sync::Arc::new(|| Ok(Some(release_for_test("Local Photo 99.0.0"))));
        self.ui.settings.check_updates_at_startup = true;
        self.updates_rt.updater = Some(updater_for_test().with_source(source));
    }

    /// Test only: another window of the app accepted the update, which waits for that window to close: here the
    /// check at start puts the strip in the corner. The other window is there while the file is kept.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn update_waits_elsewhere_for_test(&mut self) -> std::fs::File {
        let paths = craft_update::Paths::under(&localphoto_testkit::scratch("updates-strip"));
        let other_window = craft_update::self_update::hold_window_lock(&paths).unwrap();
        // What the other window's updater writes: until when (seconds since 1970) its update waits.
        std::fs::write(paths.cache.join("update-pending.txt"), format!("{}\n", i64::MAX)).unwrap();
        self.find_update_for_test();
        self.updates_rt.updater = self.updates_rt.updater.take().map(|updater| updater.with_paths(paths));
        other_window
    }
}

/// Test only: an updater whose files are all in a folder of the test's own.
#[cfg(test)]
fn updater_for_test() -> Updater {
    Updater::new(&craft_update::suite::LOCALPHOTO, "0.0.1").with_paths(craft_update::Paths::under(&localphoto_testkit::scratch("updates")))
}

/// Test only: an update to 99.0.0 with this `name`.
#[cfg(test)]
fn release_for_test(name: &str) -> craft_update::Release {
    craft_update::Release {
        tag: "v99.0.0".into(),
        version: craft_update::parse_version("99.0.0"),
        name: name.into(),
        html_url: "https://github.com/Styx-Studios/Local-Photo/releases/tag/v99.0.0".into(),
        ..Default::default()
    }
}

/// Test only: whether the updater has its card, or its strip in the corner, on the screen.
#[cfg(test)]
pub(crate) fn prompt_open(app: &LocalPhotoApp) -> bool {
    app.updates_rt.updater.as_ref().is_some_and(Updater::prompt_open)
}

pub(crate) fn check(app: &mut LocalPhotoApp) -> Result<Value, String> {
    if app.updates_rt.updater.is_none() {
        return Err("only the installed app looks for updates".into());
    }
    app.updates_rt.check_requested = true;
    if let Some(ctx) = &app.updates_rt.repaint {
        ctx.request_repaint();
    }
    Ok(Value::Null)
}

/// Take the offer of an update off the screen, for a question of the app's own: the card would cover it and
/// keep its keys. The next start, or a check the person asks for, offers it again.
pub(crate) fn step_aside(app: &mut LocalPhotoApp) {
    if let Some(updater) = &mut app.updates_rt.updater {
        // Whether there was an offer to take off makes no difference.
        updater.dismiss_offer();
    }
}

/// Whether the check at start runs: the Settings option, on by default. The decision is a
/// function of its own because really calling the check goes to the network, which tests don't.
fn wants_the_startup_update_check(settings: &AppSettings) -> bool {
    settings.check_updates_at_startup
}

pub(crate) fn tick(app: &mut LocalPhotoApp, ctx: &egui::Context) {
    let startup = wants_the_startup_update_check(&app.ui.settings);
    let asking = app.is_asking();
    let rt = &mut app.updates_rt;
    rt.repaint = Some(ctx.clone());
    let Some(updater) = &mut rt.updater else { return };
    // What the updater finds, or a failed update has to say, waits while the app asks something: the card
    // would come up over the question and take its keys. Not on the first frame, which has nothing to show
    // yet and takes the window's lock.
    let first = !std::mem::replace(&mut rt.ticked, true);
    if asking && !first {
        if updater.prompt_open() {
            updater.dismiss_offer();
        }
        return;
    }
    if std::mem::take(&mut rt.check_requested) {
        updater.check_now(ctx);
    } else if startup {
        updater.check_at_start(ctx);
    }
    updater.tick(ctx);
}

pub(crate) fn show(app: &mut LocalPhotoApp, ctx: &egui::Context) {
    if app.updates_rt.updater.is_none() {
        return;
    }
    let asking = app.is_asking();
    // The restart helper is scheduled before the app closes, so no update starts over open work.
    let can_close = !app.holds_open_work(ctx, web_time::Instant::now());
    let library = app.session.library.as_ref().filter(|l| l.on_disk).map(|l| l.dir.as_path());
    let rt = &mut app.updates_rt;
    let Some(updater) = &mut rt.updater else { return };
    // Each frame: the person may have opened another library since, and may accept an update in this one.
    updater.set_restart_args(rt.restart.args(library));
    match updater.show_if(ctx, can_close) {
        Action::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
        Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        Action::None => {}
    }
    // The window answers Help ▸ Check for Updates, so it follows the updater's status.
    (rt.manual_window_open, rt.status_message) = match updater.status() {
        Status::Idle => (false, None),
        Status::Checking => (true, Some(crate::i18n::tr("Checking for updates…").to_string())),
        Status::UpToDate => (
            true,
            Some(crate::i18n::tr("Local Photo {version} is currently the newest version available.").replace("{version}", env!("CARGO_PKG_VERSION"))),
        ),
        Status::Failed(e) => (true, Some(crate::i18n::tr("Could not check for updates:\n{error}").replace("{error}", e))),
    };
    // Like the card, the answer waits for the question on the screen ([`tick`]).
    if asking {
        return;
    }

    if rt.manual_window_open {
        let mut open = true;
        egui::Window::new(crate::i18n::tr("Local Photo Updates"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                if let Some(msg) = &rt.status_message {
                    ui.label(msg);
                }
                ui.add_space(8.0);
                if ui.button(crate::i18n::tr("OK")).clicked() {
                    rt.manual_window_open = false;
                }
            });
        if !open {
            rt.manual_window_open = false;
        }
    }

    // Closing the window dismisses the outcome it showed.
    if !rt.manual_window_open {
        updater.dismiss_status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use localphoto_engine::Session;

    #[test]
    fn default_runtime_is_idle() {
        let rt = Runtime::default();
        assert!(!rt.manual_window_open && rt.updater.is_none());
        // Without the desktop app's updater the command says so instead of waiting for nothing.
        let mut app = LocalPhotoApp::new(Session::new(), Default::default());
        assert!(app.run("app.checkForUpdates", serde_json::json!({})).is_err());
    }

    #[test]
    fn an_updated_app_comes_back_to_the_same_library() {
        let library = Path::new("/photos/Trip");
        assert_eq!(RestartAs::SameLibrary.args(Some(library)), [OsString::from("--library"), library.into()]);
        assert!(RestartAs::SameLibrary.args(None).is_empty(), "no library is open");
        assert!(RestartAs::Usual.args(Some(library)).is_empty(), "the settings name it");
        // Never the person's own library in the place of a throwaway session.
        assert_eq!(RestartAs::Memory { demo: true }.args(None), ["--memory"]);
        assert_eq!(RestartAs::Memory { demo: false }.args(None), ["--memory", "--no-demo"]);
    }

    #[test]
    fn the_startup_check_follows_the_settings_option() {
        // on with the default settings
        assert!(wants_the_startup_update_check(&AppSettings::default()));
        // off when the Settings box is turned off
        let off = AppSettings { check_updates_at_startup: false, ..AppSettings::default() };
        assert!(!wants_the_startup_update_check(&off));
    }

    #[test]
    fn startup_prompt_shows_and_closes() {
        let mut app = LocalPhotoApp::new(Session::new(), Default::default());
        let ctx = egui::Context::default();
        app.offer_update_for_test("Local Photo 99.0.0");
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            show(&mut app, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(prompt_open(&app));
        step_aside(&mut app);
        assert!(!prompt_open(&app));
    }
}
