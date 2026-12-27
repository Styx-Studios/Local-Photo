//! `localphoto-cli mcp --connect` and `run --connect` against an app behind the suite's gate, with the
//! built binary: where the token comes from, what happens when it isn't accepted, and that no
//! output repeats one.
//!
//! Every child runs with its user folders inside a `TestTokenDir`, without
//! `LOCALPHOTO_CONTROL_TOKEN`, and with `--connect` to a free port: nothing reads the user's profile
//! or the default port.

use std::io::{BufRead, Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use craft_mcp::control_auth::testing::TestTokenDir;
use craft_mcp::control_auth::{AcceptLoop, AuthLimits, ChannelName, Gate, Token};
use serde_json::{Value, json};

use crate::program;

const CHOSEN: &str = "a-token-the-user-chose-0123456789";

fn channel() -> ChannelName {
    ChannelName::new("localphoto").unwrap()
}

/// An app that answers every authenticated request with its method, and notes the methods.
struct StandIn {
    port: String,
    methods: Arc<Mutex<Vec<String>>>,
    _accepting: AcceptLoop,
}

impl StandIn {
    fn start(listener: TcpListener, token: Token) -> Self {
        let port = listener.local_addr().unwrap().port().to_string();
        let methods = Arc::new(Mutex::new(vec![]));
        let seen = Arc::clone(&methods);
        let limits = AuthLimits { timeout: Duration::from_secs(5), refused_grace: Duration::from_millis(50), ..AuthLimits::default() };
        let accepting = Gate::with_limits(token, limits)
            .spawn(listener, move |mut reader, mut writer| {
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    let msg: Value = serde_json::from_str(&line).unwrap();
                    seen.lock().unwrap().push(msg["method"].as_str().unwrap().to_owned());
                    if writeln!(writer, "{}", json!({"id": msg["id"], "ok": true, "result": {"reached": msg["method"]}})).is_err() {
                        return;
                    }
                    line.clear();
                }
            })
            .unwrap();
        Self { port, methods, _accepting: accepting }
    }

    fn methods(&self) -> Vec<String> {
        self.methods.lock().unwrap().clone()
    }
}

fn free_listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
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

/// How long a child has to end, or to say what a test waits for. It only ends a test where it never does.
const WAIT: Duration = Duration::from_secs(60);

/// A child of a test, killed if the test ends before it does.
struct Running(Child);

impl Running {
    fn start(cmd: &mut Command) -> Self {
        Self(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap())
    }

    /// Give it `stdin` as the rest of its standard input and wait for its end: whether it
    /// succeeded, its standard output and what is left of its standard error.
    fn ends(mut self, stdin: &str) -> (bool, String, String) {
        // One that refuses to start has closed the pipe: not this helper's error.
        let _ = self.0.stdin.take().unwrap().write_all(stdin.as_bytes());
        let (stdout, stderr) = (all_of(self.0.stdout.take()), all_of(self.0.stderr.take()));
        let deadline = Instant::now() + WAIT;
        let status = loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "still running after {WAIT:?}");
            std::thread::sleep(Duration::from_millis(10));
        };
        (status.success(), stdout.join().unwrap(), stderr.join().unwrap())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Ended already, in a test that went well.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Read a pipe to its end on a thread of its own, so a full one never holds the child back.
fn all_of(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = vec![];
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut bytes).unwrap();
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Run `args` as a user inside `tmp`, with `variable` as `LOCALPHOTO_CONTROL_TOKEN` and `stdin` as its
/// whole standard input: whether it succeeded, its standard output and its standard error.
fn cli(tmp: &TestTokenDir, variable: Option<&str>, args: &[&str], stdin: &str) -> (bool, String, String) {
    let mut cmd = program();
    tmp.isolate(&mut cmd, &channel());
    if let Some(value) = variable {
        cmd.env(channel().env_var(), value);
    }
    cmd.args(args).current_dir(tmp.path()).env("LOCALPHOTO_NO_PREFS", "1").env("LOCALPHOTO_CONFIG_DIR", tmp.path().join("config"));
    Running::start(&mut cmd).ends(stdin)
}

/// `mcp args`, sent one `ui_inspect`.
fn bridge(tmp: &TestTokenDir, variable: Option<&str>, args: &[&str]) -> (bool, String, String) {
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "ui_inspect", "arguments": {}}});
    cli(tmp, variable, &[&["mcp"], args].concat(), &format!("{call}\n"))
}

fn assert_reached(app: &StandIn, (ok, stdout, stderr): (bool, String, String)) {
    assert!(ok, "{stdout} {stderr}");
    let reply: Value = serde_json::from_str(stdout.lines().next().unwrap_or_default()).unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply} {stderr}");
    assert_eq!(app.methods(), ["ui.inspect"]);
}

#[test]
fn the_token_comes_from_the_apps_file_or_the_flags() {
    let tmp = TestTokenDir::new("connect").unwrap();
    // The file the app writes for its port, found by itself.
    let listener = free_listener();
    let token = Token::generate().unwrap();
    tmp.child_tokens(&channel()).write_for(&listener, &token).unwrap();
    let app = StandIn::start(listener, token);
    assert_reached(&app, bridge(&tmp, None, &["--connect", &app.port]));

    let app = StandIn::start(free_listener(), Token::parse(CHOSEN).unwrap());
    assert_reached(&app, bridge(&tmp, None, &["--connect", &app.port, "--control-token", CHOSEN]));

    let listener = free_listener();
    let token = Token::generate().unwrap();
    let file = tmp.tokens().write_for(&listener, &token).unwrap();
    let app = StandIn::start(listener, token);
    assert_reached(&app, bridge(&tmp, None, &["--connect", &app.port, "--control-token-file", &file.to_string_lossy()]));
}

/// `main` takes the variable out of the environment first thing; its value still reaches the bridge,
/// and wins over the app's file.
#[test]
fn the_token_comes_from_the_variable() {
    let tmp = TestTokenDir::new("variable").unwrap();
    let listener = free_listener();
    tmp.child_tokens(&channel()).write_for(&listener, &Token::generate().unwrap()).unwrap();
    let app = StandIn::start(listener, Token::parse(CHOSEN).unwrap());
    assert_reached(&app, bridge(&tmp, Some(CHOSEN), &["--connect", &app.port]));
}

/// No process this one starts, in any crate, inherits the variable: it is gone before `main` does
/// anything else.
#[test]
fn main_takes_the_token_variable_away_first() {
    let src = include_str!("../../src/main.rs");
    let main = src.split("\nfn main() ").nth(1).unwrap();
    let removed = main.find("std::env::remove_var(name.env_var())").expect("`main` leaves the variable in the environment");
    for later in ["alloc_release::install()", "std::env::args_os()"] {
        assert!(removed < main.find(later).unwrap(), "`{later}` runs before the variable is gone");
    }
}

#[test]
fn run_reaches_the_app_with_the_same_token() {
    let tmp = TestTokenDir::new("run").unwrap();
    let app = StandIn::start(free_listener(), Token::parse(CHOSEN).unwrap());
    for (variable, flags) in [(Some(CHOSEN), &[][..]), (None, &["--control-token", CHOSEN])] {
        let args = [&["run", "--connect", app.port.as_str()], flags, &["ui.inspect"]].concat();
        let (ok, stdout, stderr) = cli(&tmp, variable, &args, "");
        assert!(ok, "{stdout} {stderr}");
        assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap()["result"], json!({"reached": "ui.inspect"}));
    }
    assert_eq!(app.methods(), ["ui.inspect", "ui.inspect"]);
}

/// The app may start after the MCP server: the calls fail until it does, with the reason, and the
/// variable's token, gone from the environment, is still the one sent.
#[test]
fn mcp_waits_for_an_app_that_is_not_running_yet() {
    let tmp = TestTokenDir::new("later").unwrap();
    // Nobody listens there until the server says it is waiting.
    let port = free_listener().local_addr().unwrap().port();
    let mut cmd = program();
    tmp.isolate(&mut cmd, &channel()).env(channel().env_var(), CHOSEN).args(["mcp", "--connect", &port.to_string()]);
    let mut server = Running::start(&mut cmd);
    let said = std::io::BufReader::new(server.0.stderr.take().unwrap());
    let (say, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in said.lines().map_while(Result::ok) {
            // The test may be over.
            let _ = say.send(line);
        }
    });
    loop {
        let line = lines.recv_timeout(WAIT).expect("it ended, or said nothing, instead of waiting for the app");
        assert!(!line.contains(CHOSEN), "the token is printed");
        if line.contains("will retry on each call") {
            break;
        }
    }
    let app = StandIn::start(TcpListener::bind(("127.0.0.1", port)).unwrap(), Token::parse(CHOSEN).unwrap());
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "ui_inspect", "arguments": {}}});
    assert_reached(&app, server.ends(&format!("{call}\n")));
}

#[test]
fn a_token_that_cannot_be_used_ends_it_with_the_reason_on_standard_error_only() {
    let tmp = TestTokenDir::new("refused").unwrap();
    let app = StandIn::start(free_listener(), Token::generate().unwrap());
    let port = app.port.as_str();
    let wrong = "not-the-token-of-this-app-0123456789";
    for command in [&["mcp"][..], &["run"]] {
        for (variable, args, says) in [
            (None, &["--connect", port, "--control-token", wrong][..], "refused the control token"),
            (Some(wrong), &["--connect", port], "refused the control token"),
            (Some("bad-value"), &["--connect", port], "LOCALPHOTO_CONTROL_TOKEN"),
            (None, &["--connect", port, "--control-token", "bad-value"], "--control-token"),
            // A headless session has no channel.
            (None, &["--control-token", wrong], "--connect"),
            (None, &["--connect", "192.168.1.5:7980"], "loopback only"),
        ] {
            let args = [command, args, if command[0] == "run" { &["ui.inspect"][..] } else { &[] }].concat();
            let (ok, stdout, stderr) = cli(&tmp, variable, &args, "");
            assert!(!stderr.contains(wrong) && !stderr.contains("bad-value"), "a token is printed");
            assert!(!ok && stdout.is_empty(), "{command:?}: {stdout} {stderr}");
            assert!(stderr.contains(says), "{command:?}: {says}: {stderr}");
            assert!(!stderr.contains("start it with"), "the app is running: {stderr}");
        }
    }
    // No token anywhere: `run` names where it looked. (`mcp` waits: the app may not be running yet.)
    let (ok, _, stderr) = cli(&tmp, None, &["run", "--connect", port, "ui.inspect"], "");
    assert!(!ok && stderr.contains(&format!("control-{port}.token")), "{stderr}");
    assert_eq!(app.methods(), Vec::<String>::new());
}

/// It may be a token: the error says which argument it is, and never repeats it.
#[test]
fn an_argument_that_is_not_text_is_refused_without_being_repeated() {
    let tmp = TestTokenDir::new("not-text").unwrap();
    for args in [&["mcp", "--connect", "1", "--control-token"][..], &["run"], &[]] {
        let mut cmd = program();
        tmp.isolate(&mut cmd, &channel()).args(args).arg(not_text(CHOSEN)).current_dir(tmp.path());
        let (ok, stdout, stderr) = Running::start(&mut cmd).ends("");
        assert!(!stderr.contains(CHOSEN), "the value is repeated");
        assert!(!ok && stdout.is_empty(), "{stdout} {stderr}");
        assert_eq!(stderr, format!("localphoto-cli: argument {} is not valid Unicode text\n", args.len() + 1));
    }
}

/// The exit code of the program with `args`, and all it said.
fn refusal(args: &[&str]) -> (Option<i32>, String) {
    let out = program().args(args).stdin(Stdio::null()).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

/// A subcommand that doesn't take an option names it, never what comes with it, however it is stuck to the
/// name: that may be a token.
#[test]
fn an_unknown_option_is_named_without_its_value() {
    let with = |text: &str| format!("{text}{CHOSEN}");
    // The token flags are taken out of `mcp` and `run` when they are spelled right.
    let (right, mistyped) = (with("--control-token="), with("--control-tokn="));
    // One argument, as a shell passes a quoted pair; and a separator the flag doesn't have.
    let (quoted, colon, stuck) = (with("--control-token "), with("--control-token:"), with("--control-token"));
    for (option, takes_tokens) in [(&right, false), (&mistyped, true), (&quoted, true), (&colon, true), (&stuck, true)] {
        let mut lines: Vec<Vec<&str>> =
            [&[][..], &["render"], &["commands"], &["controls"], &["merge", "hdr"], &["synth-merge", "hdr"], &["snapshot"], &["calibrate"]]
                .iter()
                .map(|before| [*before, &[option.as_str()]].concat())
                .collect();
        if cfg!(feature = "denoise") {
            lines.push(vec!["denoise-serve", option]);
        }
        if takes_tokens {
            lines.push(vec!["mcp", option]);
            lines.push(vec!["run", option, "ui.inspect"]);
            lines.push(vec!["run", "ui.inspect", option]);
        }
        for args in lines {
            let (code, said) = refusal(&args);
            assert!(!said.contains(CHOSEN), "`{}` repeated the value", args[0]);
            assert_eq!(code, Some(2), "{}: {said}", args[0]);
            assert!(said.contains("`--control-tok"), "`{}` doesn't name the option: {said}", args[0]);
        }
    }
}

/// A token whose option was forgotten is an argument like any other: told by its place.
#[test]
fn an_argument_nobody_expects_is_told_by_its_place() {
    for args in [&["commands", CHOSEN][..], &["controls", CHOSEN], &["synth-merge", "hdr", CHOSEN], &["render", "a.png", CHOSEN], &[CHOSEN]] {
        let (code, said) = refusal(args);
        assert!(!said.contains(CHOSEN), "`{}` repeated it", args[0]);
        assert_eq!(code, Some(2), "{said}");
        let place = format!("argument {} is not expected here", args.len());
        assert!(args.len() == 1 || said.contains(&place), "{place}: {said}");
    }
}

/// A value that can't be read is a wrong command line, found before anything is opened, and isn't repeated.
#[test]
fn a_value_that_cannot_be_read_is_wrong_usage() {
    let mut lines = vec![
        (&["calibrate", "--max", CHOSEN][..], "--max expects a number"),
        (&["merge", "hdr", "--bracket", CHOSEN][..], "--bracket expects a number"),
        (&["merge", "panorama", "--boundary-warp", CHOSEN][..], "--boundary-warp expects a number"),
        (&["render", "a.png", "--size", CHOSEN][..], "--size expects a number"),
        (&["render", "a.png", "--quality", CHOSEN][..], "--quality expects 1..100"),
        (&["render", "a.png", "--opt", CHOSEN][..], "--opt expects key=value"),
        (&["render", "a.png", "--set", CHOSEN][..], "--set expects control=value"),
        (&["snapshot", "--size", "x"][..], "--size expects WxH"),
        (&["snapshot", "--size", CHOSEN][..], "--size expects WxH"),
        (&["snapshot", "--scale", CHOSEN][..], "--scale expects a number"),
        (&["render"][..], "missing input file"),
    ];
    if cfg!(feature = "denoise") {
        lines.push((&["denoise-serve", "--max-connections", CHOSEN][..], "--max-connections expects a number"));
        lines.push((&["denoise-serve", "--run-on", CHOSEN][..], "--run-on expects auto, gpu or cpu"));
    }
    for (args, why) in lines {
        let (code, said) = refusal(args);
        assert!(!said.contains(CHOSEN), "{args:?} repeated the value");
        assert_eq!(code, Some(2), "{args:?}: {said}");
        assert!(said.contains(why), "{args:?}: {said}");
    }
}

/// After `--` a name is a file's, also one that begins like an option.
#[test]
fn two_dashes_end_the_options() {
    let missing = "--not-an-option-0123456789.png";
    for args in [&["render", "-o", "out.png", "--", missing][..], &["calibrate", "--", missing], &["merge", "hdr", "--", missing]] {
        let (code, said) = refusal(args);
        assert_eq!(code, Some(1), "tried as a file: {said}");
        assert!(!said.contains("unknown option"), "{said}");
    }
    let (code, said) = refusal(&["render", "-o", "out.png", missing]);
    assert_eq!(code, Some(2), "{said}");
}
