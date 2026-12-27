//! No test reaches what belongs to the person at the computer: the update folders and their window lock, the
//! settings, the log, the models, the pictures and the cards, the clipboard, the system's dialogs and browser. The
//! app is born without them and only `main` connects them; the sources are read here, so that a test, or a
//! constructor, that starts to reach one fails.

use std::path::{Path, PathBuf};

/// A source file of the workspace's own crates: its path from the root, with `/`, and its text.
struct Source {
    path: String,
    text: String,
}

impl Source {
    /// The parts only tests compile: the whole file in a test folder or test module's file, else what follows the
    /// first `#[cfg(test)]` that opens a module.
    fn tests(&self) -> &str {
        let name = self.path.rsplit('/').next().unwrap_or_default();
        if self.path.contains("/tests/") || name == "tests.rs" || name.starts_with("tests_") || name.ends_with("_tests.rs") {
            return &self.text;
        }
        let inline = self.text.match_indices("#[cfg(").find(|(at, _)| {
            let mut lines = self.text[*at..].lines().filter(|l| !l.starts_with("#[allow("));
            lines.next().is_some_and(|l| l.contains("test")) && lines.next().is_some_and(|l| l.starts_with("mod ") && l.ends_with('{'))
        });
        inline.map_or("", |(at, _)| &self.text[at..])
    }
}

fn sources() -> Vec<Source> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut folders: Vec<PathBuf> = ["apps", "crates"].iter().map(|d| root.join(d)).collect();
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                let path = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                // This file names everything it looks for.
                if !path.ends_with("/system_tests.rs") {
                    found.push(Source { path, text });
                }
            }
        }
    }
    assert!(found.len() > 400, "only {} sources read", found.len());
    found
}

/// The lines of code (not comments) of `text` with `what` in them.
fn lines_with<'a>(text: &'a str, what: &str) -> Vec<&'a str> {
    text.lines().map(str::trim).filter(|l| !l.starts_with("//") && l.contains(what)).collect()
}

/// The files with `what` in their code, once per line.
fn files_with(sources: &[Source], what: &str) -> Vec<String> {
    let mut files: Vec<String> = sources.iter().flat_map(|s| lines_with(&s.text, what).into_iter().map(|_| s.path.clone())).collect();
    files.sort();
    files
}

const APP: &str = "apps/localphoto/src/main.rs";
const CLI: &str = "apps/localphoto-cli/src/main.rs";

#[test]
fn only_main_connects_the_updater() {
    let all = sources();
    assert_eq!(files_with(&all, ".connect_updater("), [APP]);
    // The real one, and the tests' own with its files in a folder of theirs.
    let made = ["crates/ui-egui/src/updates_ui.rs"; 2];
    assert_eq!(files_with(&all, "Updater::new("), made);
    let ui = all.iter().find(|s| s.path == made[0]).unwrap();
    let confined = lines_with(&ui.text, "Updater::new(").into_iter().filter(|l| l.contains(".with_paths(")).count();
    assert_eq!(confined, 1, "an updater without its own paths takes the window lock in the user's folders");
}

/// The person's folders (settings, models, pictures, cards) are looked for only by a program a person runs
/// (`localphoto_engine::host`).
#[test]
fn only_the_two_programs_connect_the_computer() {
    assert_eq!(files_with(&sources(), "host::connect("), [CLI, APP]);
    assert!(!localphoto_engine::host::connected(), "a test did");
}

/// In both programs the token's variable is out of the environment before a thread, a font scan, the update helper
/// or another program could see it; in the app only the OpenGL probe comes before. Nothing fails by itself when it
/// stays: this is the check.
#[test]
fn the_control_token_leaves_the_environment_before_anything_starts() {
    let all = sources();
    for path in [APP, CLI] {
        let source = all.iter().find(|s| s.path == path).unwrap();
        let main = source.text.split_once("\nfn main() ").unwrap().1.split("\n}\n").next().unwrap();
        let code: Vec<&str> = main.lines().map(str::trim).filter(|l| !l.starts_with("//")).collect();
        let first = |what: &str| code.iter().position(|l| l.contains(what));
        let removed = first("std::env::remove_var(").unwrap_or_else(|| panic!("{path}: the variable stays"));
        assert!(first("std::env::var_os(").is_some_and(|read| read < removed), "{path}: the value is kept for the channel");
        // The app's own, about one start: what it starts later (an update's helper starts the app) must not have it.
        assert!(path != APP || first("std::env::remove_var(window_gpu::RETRY_VAR)").is_some(), "the count of failed starts stays");
        for later in ["std::thread", "std::process::Command", "::install(", "host::connect(", "self_update::", "args_os()", "log::"] {
            assert!(first(later).is_none_or(|at| at > removed), "{path}: `{later}` comes before the variable is removed");
        }
    }
}

#[test]
fn the_programs_are_started_without_the_users_settings() {
    let all = sources();
    for (what, helper) in [
        ("CARGO_BIN_EXE_localphoto\"", "apps/localphoto/tests/it/control_channel.rs"),
        ("CARGO_BIN_EXE_localphoto-cli\"", "apps/localphoto-cli/tests/it/main.rs"),
    ] {
        assert_eq!(files_with(&all, what), [helper], "a test starts the program with the helper there");
        let helper = all.iter().find(|s| s.path == helper).unwrap();
        for isolates in ["env_remove", "LOCALPHOTO_NO_PREFS", "LOCALPHOTO_CONFIG_DIR"] {
            assert!(helper.text.contains(isolates), "{}: {isolates}", helper.path);
        }
    }
}

#[test]
fn the_tests_leave_the_users_folders_and_desktop_alone() {
    /// What only the running programs may call.
    const REACHES: [&str; 7] =
        ["load_prefs(", "open_log(", "TokenDir::for_user(", "Clipboard::new(", "FileDialog::new(", "MessageDialog::new(", "webbrowser::open("];
    let mut reached = Vec::new();
    for source in sources() {
        for what in REACHES {
            reached.extend(lines_with(source.tests(), what).into_iter().map(|l| format!("{}: {l}", source.path)));
        }
    }
    assert!(reached.is_empty(), "{}", reached.join("\n"));
}

/// A fixed name in the system's temporary folder is shared by every run, and by two of them at once. The number of the
/// process alone doesn't make it another: the system gives it again, and an old run's files are there.
#[test]
fn no_test_writes_under_a_name_every_run_shares() {
    // Only names that are looked for or compared as text: nothing is made there.
    let compared = [
        "crates/denoise/src/runtime.rs",
        "crates/engine/src/doc_path.rs",
        "crates/engine/src/import.rs",
        "crates/engine/src/tests_export.rs",
        "crates/engine/src/tests_import.rs",
        "crates/faces/src/runtime.rs",
        "crates/ui-egui/src/tests_keyword_files.rs",
        "crates/ui-egui/src/tests_lifecycle_037.rs",
        "crates/ui-egui/src/tests_temp_slider.rs",
    ];
    let shared: Vec<String> = sources()
        .iter()
        .filter(|s| !compared.contains(&s.path.as_str()))
        .flat_map(|s| lines_with(s.tests(), "env::temp_dir()").into_iter().map(|l| format!("{}: {l}", s.path)))
        .collect();
    assert!(shared.is_empty(), "use `localphoto_testkit::scratch`:\n{}", shared.join("\n"));
}
