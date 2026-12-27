//! Telling the person why Local Photo did not open, or stopped, when there is no window to say it in.
//!
//! The Windows build has no console and an app started from the Finder or a desktop menu shows no standard
//! error: the reason goes to a message box then, in the person's language, and to the log. Whoever reads
//! standard error on Windows (a terminal, a script) gets it there, and a program that drives the app through
//! its control channel never gets a box, which nobody would close.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use craft_platform::graphics::FailureText;
use localphoto_ui_egui::i18n;

use crate::logging::AppLogger;

/// Where the person is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// The system's message box.
    Box,
    Stderr,
}

/// What is being told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    /// A command line the app does not take. Outside Windows it was typed in a terminal, or a script's.
    Refusal,
    /// The window did not open, or stopped.
    Failure,
}

/// The box is for a person, and on Windows, whose build has no console, only when standard error goes nowhere.
fn place(what: What, windows: bool, stderr_lost: bool, automated: bool) -> Place {
    let shown = if windows { stderr_lost } else { what == What::Failure };
    if shown && !automated { Place::Box } else { Place::Stderr }
}

/// Whether nobody can read standard error: no handle at all, or the null device. A terminal, a file and a
/// pipe have somebody at the other end. (`craft_platform` tells the same way, and keeps it to itself.)
#[cfg(windows)]
fn stderr_lost() -> bool {
    use std::io::IsTerminal as _;
    if std::io::stderr().is_terminal() {
        return false;
    }
    winapi_util::file::typ(winapi_util::HandleRef::stderr()).map_or(true, |kind| kind.is_unknown() || kind.is_char())
}

#[cfg(not(windows))]
fn stderr_lost() -> bool {
    false
}

/// What kept the window from opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The graphics: a new driver, or another choice of graphics, may solve it. `chosen`: the variable that
    /// chose them, when it left nothing else to try.
    Graphics { chosen: Option<&'static str> },
    /// Anything else: only the error itself helps.
    Other,
}

/// The renderers `LOCALPHOTO_GPU_BACKEND` takes, as the message lists them.
const BACKENDS: &str = if cfg!(windows) {
    "dx12, vulkan, gl, glow"
} else if cfg!(target_os = "macos") {
    "metal, glow"
} else {
    "vulkan, gl, glow"
};

/// The title and the body of the message for a window that never opened: `why` is what was tried, in English,
/// and `record` the file with the rest.
fn message(cause: Cause, why: &str, record: Option<&Path>) -> (String, String) {
    let Cause::Graphics { chosen } = cause else {
        return i18n::startup_failed_message(why, record.map(|p| p.display().to_string()).as_deref());
    };
    let text = FailureText::default().translated(|source| i18n::tr(source).to_owned());
    // The suite's words name wgpu's own variable; Local Photo's is the one its documents tell of.
    let variable = chosen.unwrap_or(crate::window_gpu::BACKEND_VAR);
    let filled = |s: &str| s.replace("{app}", "Local Photo").replace("{backends}", BACKENDS).replace("WGPU_BACKEND", variable);
    let mut parts = vec![
        filled(if chosen.is_some() { &text.summary_chosen } else { &text.summary }),
        format!("{}\n{why}", filled(&text.tried)),
        filled(if cfg!(windows) { &text.driver } else { &text.driver_elsewhere }),
        filled(if chosen.is_some() { &text.chosen } else { &text.by_hand }),
    ];
    if let Some(record) = record {
        parts.push(format!("{}\n{}", filled(&text.record), record.display()));
    }
    (filled(&text.title), parts.join("\n\n"))
}

/// Who hears of a start that failed.
#[derive(Clone, Debug, Default)]
pub struct Audience {
    /// The log file of this start, when it has one.
    pub log: Option<PathBuf>,
    /// A program drives the app, or it is a test: it reads the exit code, and nobody would close a box.
    pub automated: bool,
}

impl Audience {
    /// The window never opened. `record` is the file with what the graphics did, when there is one.
    pub fn did_not_open(&self, cause: Cause, why: &str, record: Option<&Path>) {
        log::error!("Local Photo could not open its window: {why}");
        self.show(|| message(cause, why, record.or(self.log.as_deref())));
    }

    /// Local Photo stopped while its window was up.
    pub fn stopped(&self, why: &str) {
        log::error!("Local Photo stopped: {why}");
        self.show(|| i18n::stopped_message(why, self.log.as_ref().map(|p| p.display().to_string()).as_deref()));
    }

    fn show(&self, text: impl FnOnce() -> (String, String)) {
        if place(What::Failure, cfg!(windows), stderr_lost(), self.automated) == Place::Box {
            show(text());
        }
    }

    /// The app refuses its command line: `why`, which never has an option's value in it, once on standard
    /// error, once in the log file, and in a box for a person who can read neither. Only before the control
    /// channel is open: nothing is given back on the way out. `language` sets the person's language.
    pub fn refuse(&self, logger: Option<&AppLogger>, why: &str, language: impl FnOnce()) -> ExitCode {
        if let Some(logger) = logger {
            logger.error_in_file(why);
        }
        self.refuse_through(&mut std::io::stderr(), place(What::Refusal, cfg!(windows), stderr_lost(), self.automated), why, language, show);
        ExitCode::from(2)
    }

    fn refuse_through(&self, stderr: &mut impl Write, place: Place, why: &str, language: impl FnOnce(), show: impl FnOnce((String, String))) {
        // Not `eprintln!`, which panics when standard error is a closed pipe: nobody is left to tell then.
        let _ = stderr.write_all(format!("localphoto: {why}\n").as_bytes());
        if place == Place::Box {
            language();
            show((i18n::tr("Local Photo could not start").to_owned(), i18n::upper_first(why)));
        }
    }
}

fn show((title, body): (String, String)) {
    // The one button closes it: there is no answer to look at.
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(body)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_for_a_person_who_reads_nothing_else() {
        for what in [What::Refusal, What::Failure] {
            assert_eq!(place(what, true, true, false), Place::Box);
            assert_eq!(place(what, true, false, false), Place::Stderr, "a terminal, a file or a pipe shows it");
            for (windows, stderr_lost) in [(true, true), (true, false), (false, false), (false, true)] {
                assert_eq!(place(what, windows, stderr_lost, true), Place::Stderr, "nobody would close it");
            }
        }
        // An app started from the Finder shows no standard error, and there is no telling that it was.
        assert_eq!(place(What::Failure, false, false, false), Place::Box);
        assert_eq!(place(What::Refusal, false, false, false), Place::Stderr);
    }

    #[test]
    fn the_message_says_what_failed_and_the_way_out() {
        i18n::set_language(i18n::Locale::En);
        let record = Path::new("logs").join("graphics.log");
        let (title, body) = message(Cause::Graphics { chosen: None }, "dx12: no adapter", Some(&record));
        assert_eq!(title, "Local Photo could not start");
        for part in ["none of the graphics drivers", "dx12: no adapter", "LOCALPHOTO_GPU_BACKEND to one of", BACKENDS, &record.display().to_string()]
        {
            assert!(body.contains(part), "{part:?} missing from {body:?}");
        }
        assert!(!body.contains('{') && !title.contains('{'), "{title} {body}");
        // Whoever chose the graphics is told to let go of the choice, by the name it was made with.
        let (_, body) = message(Cause::Graphics { chosen: Some("WGPU_BACKEND") }, "no adapter", None);
        assert!(body.contains("variable WGPU_BACKEND chose") && !body.contains("to one of"), "{body}");
        assert!(!body.contains("in this file"), "no record, no word of one: {body}");
        // Another failure isn't blamed on the video driver.
        let (_, body) = message(Cause::Other, "the event loop", None);
        assert!(body.contains("the event loop") && !body.contains("driver"), "{body}");
    }

    /// Every phrase is in the catalogs: a new one in the suite's text shows here, not in English on a screen.
    #[test]
    fn the_message_is_translated() {
        for language in [i18n::Locale::PtBr, i18n::Locale::Es, i18n::Locale::Ja, i18n::Locale::De] {
            i18n::set_language(language);
            // Only the lookups matter here.
            let _ = FailureText::default().translated(|source| {
                assert_ne!(i18n::tr(source), source, "{language:?}: no translation");
                String::new()
            });
        }
        i18n::set_language(i18n::Locale::En);
    }

    /// The reason is on standard error whoever reads it, and in the box only for a person without a console.
    #[test]
    fn a_refused_start_tells_a_person_without_a_console() {
        let refused = |place: Place| {
            let (mut stderr, mut boxes, mut asked) = (Vec::<u8>::new(), Vec::new(), false);
            Audience::default().refuse_through(&mut stderr, place, "unknown option `--what`", || asked = true, |shown| boxes.push(shown));
            assert_eq!(String::from_utf8(stderr).unwrap(), "localphoto: unknown option `--what`\n");
            assert_eq!(asked, place == Place::Box, "the settings are read for the box alone");
            boxes
        };
        let boxes = refused(Place::Box);
        assert_eq!(boxes, [("Local Photo could not start".to_owned(), "Unknown option `--what`".to_owned())]);
        assert!(refused(Place::Stderr).is_empty());
    }
}
