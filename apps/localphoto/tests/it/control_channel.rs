//! What stops `localphoto` before a window exists: an unknown option, a port or a token that can't be
//! used, a port another program has. The window itself is never opened here; a regression that got
//! that far is killed. Every run also names a port the test holds, wherever the case allows a port:
//! an app that let the error pass would stop there, not open its window.
//!
//! The binary runs with its user folders, its settings and its library inside a `TestTokenDir`, and
//! without the user's `LOCALPHOTO_*` variables.

use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use craft_mcp::control_auth::ChannelName;
use craft_mcp::control_auth::testing::TestTokenDir;

const BIN: &str = env!("CARGO_BIN_EXE_localphoto");

fn channel() -> ChannelName {
    ChannelName::new("localphoto").unwrap()
}

/// A token as a user would choose one: no output may repeat it.
const CHOSEN: &str = "a-token-the-user-chose-0123456789";

/// The app with `args`, its user folders, settings and library inside `tmp`.
pub fn app(tmp: &TestTokenDir, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    tmp.isolate(&mut cmd, &channel());
    for folder in ["APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
        cmd.env(folder, tmp.path().join("home").join(folder));
    }
    for variable in ["LOCALPHOTO_CONTROL_PORT", "LOCALPHOTO_LOG", "RUST_LOG", "LOCALPHOTO_WINDOW_RETRY"] {
        cmd.env_remove(variable);
    }
    cmd.args(args)
        .current_dir(tmp.path())
        .env("LOCALPHOTO_NO_PREFS", "1")
        .env("LOCALPHOTO_CONFIG_DIR", tmp.path().join("config"))
        .env("LOCALPHOTO_LIBRARY", tmp.path().join("library"));
    cmd
}

/// Run `cmd`, which must end by itself, before the window, within 20 s.
pub fn ends(cmd: &mut Command) -> Output {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("still running: it went on towards the window");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

/// Run `cmd`, which must end with an error before the window; its standard error.
fn fails(cmd: &mut Command) -> String {
    let Output { status, stdout, stderr } = ends(cmd);
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    assert_eq!(status.code(), Some(2), "{stderr}");
    assert!(stdout.is_empty(), "{stdout:?}");
    stderr
}

fn stops(tmp: &TestTokenDir, env: &[(&str, &str)], args: &[&str]) -> String {
    fails(app(tmp, args).envs(env.iter().copied()))
}

/// [`stops`] with preferences, and so with a log file, in `tmp`; what the log says at the end.
fn stops_with_log(tmp: &TestTokenDir, env: &[(&str, &str)], args: &[&str]) -> (String, String) {
    let stderr = fails(app(tmp, args).env_remove("LOCALPHOTO_NO_PREFS").envs(env.iter().copied()));
    (stderr, std::fs::read_to_string(tmp.path().join("config/logs/localphoto.log")).unwrap_or_default())
}

/// A port of the test's, held so that the app can't open its channel there (and so never gets to
/// the window).
pub fn held_port() -> (TcpListener, String) {
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    (held, port)
}

/// `text` followed by what is not valid Unicode: an argument `std::env::args` would panic on, printing it.
fn not_text(text: &str) -> std::ffi::OsString {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&text.encode_utf16().chain([0xd800]).collect::<Vec<_>>())
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec([text.as_bytes(), &[0xff]].concat())
    }
}

/// It may be a token: the app says which argument it is, and stops before anything opens.
#[test]
fn an_argument_that_is_not_text_stops_the_app_without_being_repeated() {
    let (_held, port) = held_port();
    for before in [&["--control-token"][..], &[]] {
        let tmp = TestTokenDir::new("not-text").unwrap();
        let mut cmd = app(&tmp, &["--control", &port]);
        let stderr = fails(cmd.args(before).arg(not_text(CHOSEN)).env_remove("LOCALPHOTO_NO_PREFS"));
        let log = std::fs::read_to_string(tmp.path().join("config/logs/localphoto.log")).unwrap_or_default();
        for said in [&stderr, &log] {
            assert!(!said.contains(CHOSEN), "the value is repeated");
            assert_eq!(said.matches(&format!("argument {} is not valid Unicode text", before.len() + 3)).count(), 1, "{said}");
        }
    }
}

#[test]
fn a_taken_port_stops_the_app_before_the_window() {
    let tmp = TestTokenDir::new("taken").unwrap();
    let (held, port) = held_port();
    let failed = format!("failed to bind 127.0.0.1:{port}");
    let stderr = stops(&tmp, &[], &["--control", &port]);
    assert!(stderr.contains(&failed), "{stderr}");
    let file = tmp.child_tokens(&channel()).file_for_port(held.local_addr().unwrap().port());
    assert!(!file.exists(), "no token is written for a port it doesn't have");
    assert!(!tmp.path().join("library").exists(), "it went on to the library");
    // The same for a port from the variable.
    let stderr = stops(&tmp, &[("LOCALPHOTO_CONTROL_PORT", &port)], &[]);
    assert!(stderr.contains(&failed), "{stderr}");
}

#[test]
fn a_taken_port_is_said_once_on_standard_error_and_once_in_the_log() {
    let tmp = TestTokenDir::new("once").unwrap();
    let (_held, port) = held_port();
    let failed = format!("failed to bind 127.0.0.1:{port}");
    let (stderr, log) = stops_with_log(&tmp, &[], &["--control", &port]);
    assert_eq!(stderr.matches(&failed).count(), 1, "{stderr}");
    assert_eq!(log.matches(&failed).count(), 1, "{log}");
}

/// An option the app doesn't know stops it before the channel and the window. Only its name is said,
/// in either form: the value may be a token.
#[test]
fn an_unknown_option_stops_the_app_naming_only_the_option() {
    let (_held, port) = held_port();
    let inline = format!("--control-tokn={CHOSEN}");
    let (by_flag, by_variable) = (["--control", port.as_str()], [("LOCALPHOTO_CONTROL_PORT", port.as_str())]);
    for (before, env) in [(&by_flag[..], &[][..]), (&[], &by_variable)] {
        for option in [&[inline.as_str()][..], &["--control-tokn", CHOSEN]] {
            let tmp = TestTokenDir::new("unknown").unwrap();
            let (stderr, log) = stops_with_log(&tmp, env, &[before, option].concat());
            for said in [&stderr, &log] {
                assert!(!said.contains(CHOSEN), "the value is repeated");
                assert_eq!(said.matches("unknown option `--control-tokn`").count(), 1, "{said}");
                assert!(!said.contains("failed to bind"), "{said}");
            }
            assert!(!tmp.path().join("library").exists(), "it went on to the library");
        }
    }
}

/// The token in one argument with its flag, as quotes or a wrong separator leave it.
#[test]
fn a_token_stuck_to_its_flag_is_said_nowhere() {
    let (_held, port) = held_port();
    for arg in [format!("--control-token {CHOSEN}"), format!("--control-token:{CHOSEN}"), format!("--what {CHOSEN}")] {
        let tmp = TestTokenDir::new("stuck").unwrap();
        let (stderr, log) = stops_with_log(&tmp, &[], &["--control", &port, &arg]);
        for said in [&stderr, &log] {
            assert!(!said.contains(CHOSEN), "the value is repeated");
            assert!(said.contains(arg.split([' ', ':']).next().unwrap()), "{said}");
        }
        assert!(!tmp.path().join("library").exists(), "it went on to the library");
    }
}

/// Behind it an option's name is a file's: the app gets as far as the port.
#[test]
fn two_dashes_end_the_options() {
    let tmp = TestTokenDir::new("dashes").unwrap();
    let (_held, port) = held_port();
    let stderr = stops(&tmp, &[], &["--control", &port, "--", "--what", "--help"]);
    assert!(stderr.contains("failed to bind") && !stderr.contains("--what"), "{stderr}");
}

#[test]
fn help_and_version_win_over_an_unknown_option() {
    let tmp = TestTokenDir::new("help").unwrap();
    for (last, says) in [("--help", "localphoto "), ("--version", "localphoto ")] {
        let out = ends(&mut app(&tmp, &["--control-tokn", CHOSEN, "--control-token", "short", last]));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{last}");
        assert!(stdout.starts_with(says) && !stdout.contains(CHOSEN), "{stdout}");
    }
}

/// Taken with its folder, not for an unknown option: the app gets as far as the port.
#[test]
fn the_library_is_given_in_either_form() {
    let tmp = TestTokenDir::new("library").unwrap();
    let (_held, port) = held_port();
    for library in [&["--library", "photos"][..], &["--library=photos"]] {
        let stderr = stops(&tmp, &[], &[library, &["--control", &port]].concat());
        assert!(stderr.contains("failed to bind") && !stderr.contains("unknown option"), "{stderr}");
    }
}

/// The token file is the client's option: the app says which are its own.
#[test]
fn the_token_file_option_is_the_clients() {
    let tmp = TestTokenDir::new("token-file").unwrap();
    let (_held, port) = held_port();
    for option in [&["--control-token-file", CHOSEN][..], &[&format!("--control-token-file={CHOSEN}")]] {
        let stderr = stops(&tmp, &[], &[&["--control", &port], option].concat());
        assert!(!stderr.contains(CHOSEN), "the value is repeated");
        for says in ["--control-token-file", "localphoto-cli", "--control-token or LOCALPHOTO_CONTROL_TOKEN"] {
            assert!(stderr.contains(says), "{stderr}");
        }
    }
}

#[test]
fn what_stands_in_the_ports_place_is_never_repeated() {
    let tmp = TestTokenDir::new("port").unwrap();
    let (_held, port) = held_port();
    for args in [&["--control", CHOSEN][..], &[&format!("--control={CHOSEN}")], &["--control", "--control-token=bad-value"], &["--control"]] {
        let stderr = stops(&tmp, &[("LOCALPHOTO_CONTROL_PORT", &port)], args);
        assert_eq!(stderr, "localphoto: --control needs a port number from 1 to 65535\n");
    }
}

#[test]
fn a_token_that_cannot_be_used_stops_the_app_before_the_window() {
    let tmp = TestTokenDir::new("bad-token").unwrap();
    // The token is looked at first: a regression would stop at the port, never open the window.
    let (_held, port) = held_port();
    let bad = "bad-value";
    let stderr = stops(&tmp, &[("LOCALPHOTO_CONTROL_TOKEN", bad)], &["--control", &port]);
    assert!(!stderr.contains(bad), "the value is repeated");
    assert!(stderr.contains("LOCALPHOTO_CONTROL_TOKEN") && stderr.contains("stays closed"), "{stderr}");
    let stderr = stops(&tmp, &[], &["--control", &port, "--control-token", bad]);
    assert!(!stderr.contains(bad), "the value is repeated");
    assert!(stderr.contains("--control-token") && !stderr.contains("unknown option"), "{stderr}");
    // (A token without a port, and a bad port in the variable, leave no port to hold: they are
    // `control_args`' own tests.)
}
