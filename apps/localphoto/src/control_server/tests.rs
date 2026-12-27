//! The control server's tests: the transport after the token (lines, replies, waits) and the channel
//! behind the suite's gate. Every token lives in a `TestTokenDir`, removed when the test ends, never
//! in the user's profile; no test reads `LOCALPHOTO_CONTROL_TOKEN` or the default port.

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use craft_mcp::control_auth::testing::TestTokenDir;
use craft_mcp::control_auth::{BUSY_CONNECTIONS, ConnectError, REFUSED, TokenDir, TokenSource};
use craft_mcp::remote::Remote;

use super::*;

/// How long a test waits for what must happen. It only ends a test where it never does.
const WAIT: Duration = Duration::from_secs(20);

/// The gate's limits for a test: a refusal drains for 50 ms.
fn short_limits() -> AuthLimits {
    AuthLimits { refused_grace: Duration::from_millis(50), ..auth_limits() }
}

/// [`short_limits`] with an idle limit of 100 ms.
fn short_idle() -> AuthLimits {
    AuthLimits { idle_timeout: Some(Duration::from_millis(100)), ..short_limits() }
}

/// The channel on a free port before the window, its token generated in `tokens`; and the port.
fn listen_in(tokens: &TokenDir, limits: AuthLimits) -> (Control, Requests, u16) {
    listen_with(tokens, limits, None)
}

/// [`listen_in`] for an app that was started with `variable`. (The token is generated all the same.)
fn listen_with(tokens: &TokenDir, limits: AuthLimits, variable: Option<OsString>) -> (Control, Requests, u16) {
    let control = Control::new(variable);
    let listener = bind(0, Duration::ZERO).unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = control.serve(listener, limits, |l| ServerToken::establish_with(l, None, Some(tokens))).unwrap();
    (control, requests, port)
}

/// An open channel for the tests of other modules, its token file in `folder`, in an app started with
/// `variable`.
pub fn open_channel_in(folder: std::path::PathBuf, variable: Option<OsString>) -> Control {
    listen_with(&TokenDir::at(folder), short_limits(), variable).0
}

/// [`listen_in`] `tmp`, with a window attached.
fn open_in(tmp: &TestTokenDir, limits: AuthLimits) -> (Control, Receiver<ControlRequest>, u16) {
    let (control, requests, port) = listen_in(&tmp.tokens(), limits);
    (control, requests.attach(&egui::Context::default()), port)
}

/// What `mcp --connect` sends, read from `tmp`'s folder only.
fn lookup_in(tmp: &TestTokenDir) -> TokenSource {
    TestTokenDir::lookup(&channel_name().unwrap(), tmp.tokens())
}

fn connect_to(port: u16, tmp: &TestTokenDir) -> Result<Remote, ConnectError> {
    Remote::connect_authenticated(&format!("127.0.0.1:{port}"), lookup_in(tmp))
}

/// [`connect_to`], again while the channel says it is full.
fn connect_when_free(port: u16, tmp: &TestTokenDir) -> Remote {
    let deadline = Instant::now() + WAIT;
    loop {
        match connect_to(port, tmp) {
            Ok(remote) => return remote,
            Err(ConnectError::Busy(_)) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("no place was freed for the next client: {e}"),
        }
    }
}

/// A connection of its own that has sent `text` in one write.
fn dial(port: u16, text: &str) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_nodelay(true).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.write_all(text.as_bytes()).unwrap();
    stream
}

/// Everything the server answers to `text`, sent in one write, until it closes.
fn exchange(port: u16, text: &str) -> String {
    let mut all = String::new();
    dial(port, text).read_to_string(&mut all).expect("the server answers and closes");
    all
}

/// The next line `client` reads, as JSON.
fn reply(client: &mut BufReader<TcpStream>) -> Value {
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// The handshake line with `token`.
fn auth(token: &str) -> String {
    json!({"id": 1, "method": "auth", "params": {"token": token}}).to_string()
}

/// The handshake line with the token `tmp` holds for `port`.
fn auth_for(port: u16, tmp: &TestTokenDir) -> String {
    auth(tmp.tokens().read_port(port).expect("the token file of the port").as_str())
}

/// The server's answer to [`auth`].
fn authenticated() -> Value {
    json!({"id": 1, "ok": true, "result": {"authenticated": true}})
}

/// A stand-in window: it answers every request with its own method, until dropped.
struct Window {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Window {
    fn answering(requests: Receiver<ControlRequest>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                if let Ok(req) = requests.recv_timeout(Duration::from_millis(10))
                    && req.take()
                {
                    // The client may be gone.
                    let _ = req.reply.send(json!({"ok": true, "result": req.method}));
                }
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const RUN: &str = r#"{"id":2,"method":"engine.execute","params":{"command":"photo.rate","params":{"rating":1}}}"#;

/// Nothing reached the window, also not a little later.
fn assert_nothing_ran(requests: &Receiver<ControlRequest>) {
    if let Ok(req) = requests.recv_timeout(Duration::from_millis(300)) {
        panic!("`{}` reached the window", req.method);
    }
}

// The channel behind the gate.

#[test]
fn a_request_before_the_token_never_runs() {
    let tmp = TestTokenDir::new("no-auth").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_limits());
    // A command as the first line and another behind it; then a browser's cross-origin POST.
    let http = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n{RUN}\n");
    for sent in [format!("{RUN}\n{RUN}\n"), http] {
        let answer = exchange(port, &sent);
        assert_eq!(answer.lines().collect::<Vec<_>>(), [json!({"ok": false, "error": REFUSED}).to_string()]);
    }
    assert_nothing_ran(&requests);
}

#[test]
fn a_wrong_token_is_refused_and_the_request_behind_it_never_runs() {
    let tmp = TestTokenDir::new("wrong").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_limits());
    let answer = exchange(port, &format!("{}\n{RUN}\n", auth("not-the-token-of-this-run-0123456789")));
    assert_eq!(answer.lines().collect::<Vec<_>>(), [json!({"ok": false, "error": REFUSED}).to_string()]);
    assert_nothing_ran(&requests);
}

#[test]
fn the_right_token_is_served_with_the_request_sent_alongside_it() {
    let tmp = TestTokenDir::new("right").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_limits());
    let _window = Window::answering(requests);
    // The junk behind the request ends the connection, with the reason; what follows it never runs.
    let answer = exchange(port, &format!("{}\n{RUN}\nhello\n{RUN}\n", auth_for(port, &tmp)));
    let lines: Vec<Value> = answer.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3, "{answer}");
    assert_eq!(lines[0], authenticated());
    assert_eq!(lines[1], json!({"id": 2, "ok": true, "result": "engine.execute"}));
    assert!(lines[2]["error"].as_str().unwrap().contains("closing the connection"), "{answer}");
    // And the suite's bridge finds the token by itself.
    let mut remote = connect_to(port, &tmp).unwrap();
    assert_eq!(remote.call("ui.inspect", json!({})), Ok(json!("ui.inspect")));
}

/// With all of [`MAX_CONNECTIONS`] taken, a client with the right token is told `busy`, and the
/// request it sent along never runs.
#[test]
fn a_connection_past_the_limit_is_busy_and_runs_nothing() {
    let tmp = TestTokenDir::new("busy").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_limits());
    assert_eq!(short_limits().max_authenticated, MAX_CONNECTIONS);
    let held: Vec<Remote> = (0..MAX_CONNECTIONS).map(|n| connect_to(port, &tmp).unwrap_or_else(|e| panic!("connection {n}: {e}"))).collect();
    let answer = exchange(port, &format!("{}\n{RUN}\n", auth_for(port, &tmp)));
    assert_eq!(answer.lines().collect::<Vec<_>>(), [json!({"ok": false, "error": BUSY_CONNECTIONS}).to_string()]);
    assert_nothing_ran(&requests);
    drop(held);
}

#[test]
fn idle_connections_return_their_place_without_dispatching() {
    for input in ["", "{\"method\":\"engine.execute\""] {
        let tmp = TestTokenDir::new("idle").unwrap();
        let (_control, requests, port) = open_in(&tmp, AuthLimits { max_authenticated: 1, ..short_idle() });
        let answer = exchange(port, &format!("{}\n{input}", auth_for(port, &tmp)));
        let lines: Vec<Value> = answer.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2, "{answer}");
        assert_eq!(lines[0], authenticated());
        assert_eq!(lines[1]["ok"], false);
        assert!(lines[1]["error"].as_str().unwrap().contains("idle read timed out"), "{answer}");
        assert_nothing_ran(&requests);
        // The one place is free for the next client.
        drop(connect_when_free(port, &tmp));
    }
}

#[test]
fn persistent_requests_and_slow_replies_outlive_the_idle_read_timeout() {
    let tmp = TestTokenDir::new("slow").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_idle());
    let request = |id: u64| format!("{}\n", json!({"id": id, "method": "engine.commands"}));
    // Each request reaches the socket before the server reads it (the next one while the server
    // waits for the reply), so only the reply waits outlast the idle timeout, however slowly this
    // thread runs.
    let mut client = BufReader::new(dial(port, &format!("{}\n{}", auth_for(port, &tmp), request(2))));
    assert_eq!(reply(&mut client), authenticated());
    for id in [2, 3] {
        let req = requests.recv_timeout(WAIT).unwrap();
        assert_eq!(req.method, "engine.commands");
        assert!(req.take());
        if id == 2 {
            client.get_mut().write_all(request(3).as_bytes()).unwrap();
        } else {
            client.get_mut().shutdown(std::net::Shutdown::Write).unwrap();
        }
        // A dispatched command waits for its reply, not for socket input.
        std::thread::sleep(Duration::from_millis(250));
        req.reply.send(json!({"ok": true, "result": id})).unwrap();
        assert_eq!(reply(&mut client), json!({"id": id, "ok": true, "result": id}));
    }
    let mut rest = String::new();
    client.read_to_string(&mut rest).unwrap();
    assert!(rest.is_empty(), "{rest}");
}

#[test]
fn the_token_file_lives_as_long_as_the_channel() {
    let tmp = TestTokenDir::new("file").unwrap();
    let (control, _requests, port) = open_in(&tmp, short_limits());
    let file = tmp.tokens().file_for_port(port);
    assert!(file.is_file(), "{}", file.display());
    drop(control);
    assert!(!file.exists(), "the file goes with the channel");
    assert!(bind(port, WAIT).is_ok(), "the port was closed");

    // The same through the handle, from another thread; closing twice is harmless.
    let (control, _requests, port) = open_in(&tmp, short_limits());
    let file = tmp.tokens().file_for_port(port);
    assert!(file.is_file());
    let handle = control.handle();
    std::thread::spawn(move || handle.close()).join().unwrap();
    assert!(!file.exists());
    drop(control);
}

/// The token file goes before the port is let go: an app that takes the port next writes its own there.
#[test]
fn the_token_file_goes_before_the_port() {
    let open = include_str!("../control_server.rs").split_once("struct Open {").unwrap().1.split_once('}').unwrap().0;
    let place = |field: &str| open.find(field).unwrap_or_else(|| panic!("no {field} in {open}"));
    assert!(place("_token: ServerToken") < place("_accepting: AcceptLoop"), "fields drop in the order they are written");
}

#[test]
fn a_taken_port_is_not_opened() {
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let e = bind(port, Duration::ZERO).unwrap_err();
    assert!(e.contains(&format!("failed to bind 127.0.0.1:{port}")), "{e}");
    // An app started again waits for the one it replaces to let go.
    let waiting = std::thread::spawn(move || bind(port, WAIT).map(|_| ()));
    std::thread::sleep(Duration::from_millis(100));
    drop(held);
    assert_eq!(waiting.join().unwrap(), Ok(()));
}

/// The app that takes this one's place (a graphics failure) finds the port and the variable.
#[test]
fn handing_the_channel_over_lets_the_port_go_and_passes_the_variable_on() {
    let tmp = TestTokenDir::new("hand-over").unwrap();
    let value = std::ffi::OsString::from("a-token-the-user-chose-0123456789");
    let control = Control::new(Some(value.clone()));
    let listener = bind(0, Duration::ZERO).unwrap();
    let port = listener.local_addr().unwrap().port();
    let _requests = control.serve(listener, short_limits(), |l| tmp.establish(l, None)).unwrap();
    let mut next = Command::new("localphoto");
    control.handle().hand_over(&mut next);
    assert!(!tmp.tokens().file_for_port(port).exists());
    assert!(bind(port, WAIT).is_ok(), "the port was let go");
    let variable = channel_name().unwrap().env_var();
    assert!(next.get_envs().any(|(k, v)| k == variable.as_str() && v == Some(&value)));
    // The token of `--control-token` wins over it here as it did there, and is on no command line.
    let chosen = std::ffi::OsString::from("a-token-given-by-option-0123456789");
    let control = Control::new(Some(value));
    control.0.flag.set(chosen.clone()).unwrap();
    let mut next = Command::new("localphoto");
    control.handle().hand_over(&mut next);
    assert!(next.get_envs().any(|(k, v)| k == variable.as_str() && v == Some(&chosen)));
    // Without one, nothing is set.
    let mut next = Command::new("localphoto");
    Control::new(None).handle().hand_over(&mut next);
    assert_eq!(next.get_envs().count(), 0);
}

/// Every other program the app starts goes without the variable.
#[test]
fn started_programs_never_get_the_token_variable() {
    let variable = channel_name().unwrap().env_var();
    let c = command("explorer");
    assert_eq!(c.get_program(), "explorer");
    assert!(c.get_envs().any(|(k, v)| k == variable.as_str() && v.is_none()), "{variable} is not removed");
    // And they are all made there. (`window_gpu` starts the app again, through `hand_over`.)
    for (file, src) in [("main.rs", include_str!("../main.rs")), ("editors.rs", include_str!("../editors.rs"))] {
        let code = src.split("\nmod tests {").next().unwrap();
        assert!(!code.contains("Command::new("), "{file} starts a program without `control_server::command`");
    }
}

/// Also the programs other crates start (the update helper, the engine's): the variable is gone from
/// the environment before `main` does anything else.
#[test]
fn main_takes_the_token_variable_away_first() {
    let src = include_str!("../main.rs");
    let main = src.split("\nfn main() ").nth(1).unwrap();
    let removed = main.find("std::env::remove_var(name.env_var())").expect("`main` leaves the variable in the environment");
    for later in ["self_update::finish(", "logging::install()", "record_panics(", "alloc_release::install()", "std::env::args_os()"] {
        assert!(removed < main.find(later).unwrap(), "`{later}` runs before the variable is gone");
    }
}

/// A request that comes while the library loads waits for the window: attaching the window's
/// context asks for the frame that answers it.
#[test]
fn a_request_before_the_window_is_answered_after_attach() {
    let tmp = TestTokenDir::new("early").unwrap();
    let (_control, early, port) = listen_in(&tmp.tokens(), short_limits());
    let mut remote = connect_to(port, &tmp).unwrap();
    let client = std::thread::spawn(move || remote.call("ui.inspect", json!({})));
    // It is in the queue before there is a window: taken out to see that, and put back.
    let req = early.requests.recv_timeout(WAIT).unwrap();
    let (queue, requests) = channel();
    queue.send(req).unwrap();
    let early = Requests { requests, ui: early.ui };

    let ctx = egui::Context::default();
    let (woken, frames) = channel();
    ctx.set_request_repaint_callback(move |_| {
        // The test may be over.
        let _ = woken.send(());
    });
    assert!(frames.try_recv().is_err());
    let requests = early.attach(&ctx);
    assert!(frames.try_recv().is_ok(), "no frame was asked for: the request would wait for an unrelated one");
    // What that frame does.
    let req = requests.try_recv().unwrap();
    assert!(req.take());
    req.reply.send(json!({"ok": true, "result": 7})).unwrap();
    assert_eq!(client.join().unwrap(), Ok(json!(7)));
}

/// The Windows build has no standard error: the log says where the token is, and never the token.
#[test]
fn opening_the_channel_logs_the_token_file() {
    let tmp = TestTokenDir::new("log").unwrap();
    // The only test of this binary that installs the app's logger; not with the user's own filter.
    let log = crate::logging::install_with(crate::logging::Filter::parse(crate::logging::DEFAULT_FILTER))
        .unwrap()
        .attach_dir(&tmp.path().join("logs"))
        .unwrap();
    let (_control, _requests, port) = open_in(&tmp, short_limits());
    let text = std::fs::read_to_string(log).unwrap();
    let file = tmp.tokens().file_for_port(port);
    assert!(text.contains(&format!("listening on 127.0.0.1:{port}")), "{text}");
    assert!(text.contains(&file.display().to_string()), "{text}");
    let token = tmp.tokens().read_port(port).unwrap();
    assert!(!text.contains(token.as_str()), "the token is in the log");
}

/// A program the app starts while a client is connected doesn't keep the connection open: when the
/// server closes it, the client sees that at once, not when the program exits.
#[cfg(windows)]
#[test]
fn a_program_started_meanwhile_does_not_hold_the_connection_open() {
    let tmp = TestTokenDir::new("inherit").unwrap();
    let (_control, _requests, port) = open_in(&tmp, short_limits());
    let mut client = BufReader::new(dial(port, &format!("{}\n", auth_for(port, &tmp))));
    assert_eq!(reply(&mut client), authenticated());
    // the connection is being served: start a program that lives about 4 s
    let mut child = Command::new("cmd").args(["/c", "ping -n 5 127.0.0.1 >nul"]).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    // junk makes the server answer once and close
    client.get_mut().write_all(b"hello\n").unwrap();
    let t0 = Instant::now();
    let mut text = String::new();
    let read = client.read_to_string(&mut text);
    let waited = t0.elapsed();
    let _ = child.wait();
    assert!(read.is_ok(), "the close must be clean, not a reset: {read:?}");
    assert!(text.contains("closing the connection"), "{text}");
    assert!(waited < Duration::from_secs(2), "the client saw the close only after {waited:?}, when the program exited");
}

/// The same for an app that closes: the program it started runs on, and the client sees the end of
/// the connection when the app ends. (This test binary again is the app; its program echoes the
/// test's pipe, so it is alive while the client looks and ends with the test, also a failed one.)
#[cfg(windows)]
#[test]
fn the_connection_ends_with_the_app_while_a_program_it_started_runs() {
    const APP: &str = "LOCALPHOTO_TEST_APP_ENDS";
    if let Some(tokens) = std::env::var_os(APP).map(std::path::PathBuf::from) {
        let (control, requests, port) = listen_in(&TokenDir::at(tokens), short_limits());
        let requests = requests.attach(&egui::Context::default());
        println!("port {port}");
        // Never answered: the app ends with the request in hand.
        let req = requests.recv_timeout(WAIT).unwrap();
        assert!(req.take());
        drop(command("findstr").arg("^").spawn().unwrap());
        control.handle().close();
        std::process::exit(0);
    }
    let tmp = TestTokenDir::new("app-ends").unwrap();
    let tokens = tmp.path().join("tokens");
    let mut app = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "control_server::tests::the_connection_ends_with_the_app_while_a_program_it_started_runs", "--nocapture"])
        .env(APP, &tokens)
        .env("LOCALPHOTO_NO_PREFS", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut echo = app.stdin.take().unwrap();
    let mut said = BufReader::new(app.stdout.take().unwrap());
    let port: u16 = loop {
        let mut line = String::new();
        assert!(said.read_line(&mut line).unwrap() > 0, "the app ended without a channel");
        if let Some((_, port)) = line.split_once("port ") {
            break port.trim().parse().unwrap();
        }
    };
    let token = TokenDir::at(tokens).read_port(port).unwrap();
    let mut client = BufReader::new(dial(port, &format!("{}\n{RUN}\n", auth(token.as_str()))));
    client.get_ref().set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    assert_eq!(reply(&mut client), authenticated());
    assert!(app.wait().unwrap().success());
    let t0 = Instant::now();
    let mut rest = String::new();
    let end = client.read_to_string(&mut rest);
    let waited = t0.elapsed();
    writeln!(echo, "still running").unwrap();
    drop(echo);
    let mut echoed = String::new();
    said.read_to_string(&mut echoed).unwrap();
    assert!(echoed.contains("still running"), "the program had ended: nothing was tested");
    assert!(waited < Duration::from_secs(2), "the app was gone, and the client was still waiting after {waited:?} ({end:?})");
    assert!(rest.is_empty(), "{rest}");
}

/// And for a channel whose window is gone while the process stays: the next request ends the
/// connection.
#[cfg(windows)]
#[test]
fn a_connection_without_a_window_ends_while_a_program_runs() {
    let tmp = TestTokenDir::new("no-window-left").unwrap();
    let (control, requests, port) = open_in(&tmp, short_limits());
    let mut client = BufReader::new(dial(port, &format!("{}\n", auth_for(port, &tmp))));
    client.get_ref().set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    assert_eq!(reply(&mut client), authenticated());
    // Ends with its standard input, which this test holds.
    let mut program = command("findstr").arg("^").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
    drop((control, requests));
    client.get_mut().write_all(format!("{RUN}\n").as_bytes()).unwrap();
    let t0 = Instant::now();
    let mut rest = String::new();
    let end = client.read_to_string(&mut rest);
    let waited = t0.elapsed();
    assert!(program.try_wait().unwrap().is_none(), "the program had ended: nothing was tested");
    drop(program.stdin.take());
    program.wait().unwrap();
    assert!(waited < Duration::from_secs(2), "the client was still waiting after {waited:?} ({end:?})");
    assert!(end.is_ok() && rest.is_empty(), "the close must be clean: {end:?} {rest}");
}

/// What the handshake read past its line is not lost, wherever the packet ended.
#[test]
fn a_request_split_after_the_token_is_put_together() {
    let tmp = TestTokenDir::new("split").unwrap();
    let (_control, requests, port) = open_in(&tmp, short_limits());
    let _window = Window::answering(requests);
    let (first, second) = RUN.split_at(20);
    let mut client = BufReader::new(dial(port, &format!("{}\n{first}", auth_for(port, &tmp))));
    assert_eq!(reply(&mut client), authenticated());
    client.get_mut().write_all(format!("{second}\n").as_bytes()).unwrap();
    assert_eq!(reply(&mut client), json!({"id": 2, "ok": true, "result": "engine.execute"}));
}

// How long a request waits for its reply.

/// Issue #718: an app that draws no frames (a hidden Wayland window) gets the request given up with
/// a reason, quickly, and the app then skips it instead of running it late.
#[test]
fn a_request_to_an_app_drawing_no_frames_is_given_up_with_a_reason() {
    let (req, rrx) = ControlRequest::new("ui.inspect", json!({}));
    let t0 = Instant::now();
    let r = await_reply(&rrx, &req.state, || Some(7), || {}, Duration::from_millis(50), Duration::from_secs(10));
    // the frame window (50 ms), not the 10 s timeout; the margin is for a slow machine
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("not visible"), "{r}");
    assert!(!req.take(), "the app does not run it once it shows up");
}

/// A window that isn't there yet is not one that stopped drawing: the request waits for it as long as
/// for a reply, then says that nothing ran.
#[test]
fn a_request_to_an_app_without_a_window_yet_waits_for_it() {
    let (req, rrx) = ControlRequest::new("ui.inspect", json!({}));
    let t0 = Instant::now();
    let r = await_reply(&rrx, &req.state, || None, || {}, Duration::from_millis(20), Duration::from_millis(400));
    assert!(t0.elapsed() >= Duration::from_millis(400), "given up after {:?}", t0.elapsed());
    assert_eq!(r, json!({"ok": false, "error": NO_WINDOW_ERROR}));
    assert!(!req.take(), "the app does not run it once the window opens");
    // Once the window is there, its frames count from then on.
    let (req, rrx) = ControlRequest::new("ui.inspect", json!({}));
    let t0 = Instant::now();
    let frames = || (t0.elapsed() >= Duration::from_millis(300)).then_some(1);
    let r = await_reply(&rrx, &req.state, frames, || {}, Duration::from_millis(100), Duration::from_secs(10));
    assert!(t0.elapsed() >= Duration::from_millis(400), "given up after {:?}", t0.elapsed());
    assert_eq!(r["error"], HIDDEN_WINDOW_ERROR);
}

/// A request the app is running is not given up because frames stopped (a long command blocks the
/// frame loop), and its reply arrives.
#[test]
fn a_request_being_run_waits_for_its_reply() {
    let (req, rrx) = ControlRequest::new("export.run", json!({}));
    assert!(req.take());
    let reply = req.reply.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let _ = reply.send(json!({"ok": true, "result": 1}));
    });
    let r = await_reply(&rrx, &req.state, || Some(7), || {}, Duration::from_millis(20), Duration::from_secs(10));
    assert_eq!(r["ok"], true, "{r}");
    worker.join().unwrap();
}

/// Frames still coming: the request just waits, then is answered.
#[test]
fn a_drawing_app_is_waited_for() {
    let (req, rrx) = ControlRequest::new("ui.inspect", json!({}));
    let n = AtomicU64::new(0);
    let reply = req.reply.clone();
    let state = Arc::clone(&req.state);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        let _ = reply.send(json!({"ok": true, "result": 2}));
    });
    let r = await_reply(&rrx, &state, || Some(n.fetch_add(1, Ordering::SeqCst)), || {}, Duration::from_millis(30), Duration::from_secs(10));
    assert_eq!(r["ok"], true, "{r}");
    worker.join().unwrap();
}

// The lines after the token.

/// [`serve_lines`] on `input`, the refusal written as a line of its own.
fn serve_plain<R: Read>(input: R, handle: impl FnMut(String, Value) -> Option<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(why) = serve_lines(&mut BufReader::new(input), &mut out, handle) {
        writeln!(out, "{}", json!({"ok": false, "error": why})).unwrap();
    }
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn run(input: &[u8]) -> (Vec<Value>, Vec<String>) {
    let mut calls = Vec::new();
    let replies = serve_plain(input, |m, _p| {
        calls.push(m);
        Some(json!({"ok": true, "result": null}))
    });
    (replies, calls)
}

#[test]
fn requests_are_answered_in_order_with_ids() {
    let (r, calls) = run(b"{\"id\":1,\"method\":\"a\"}\n\n{\"id\":2,\"method\":\"b\",\"params\":{}}\r\n{\"method\":\"c\"}");
    assert_eq!(calls, ["a", "b", "c"]);
    assert_eq!(r.len(), 3);
    assert_eq!(r[0]["id"], 1);
    assert_eq!(r[1]["id"], 2);
    assert_eq!(r[2]["id"], Value::Null);
}

#[test]
fn http_request_closes_before_the_body_runs() {
    // A browser's cross-origin `fetch` POST: the request line is rejected and the connection
    // closed, so the JSON body is never executed.
    let http = b"POST / HTTP/1.1\r\nHost: 127.0.0.1:7980\r\nContent-Type: text/plain\r\n\r\n\
        {\"id\":1,\"method\":\"engine.execute\",\"params\":{\"command\":\"folder.move\"}}\n";
    let (r, calls) = run(http);
    assert!(calls.is_empty(), "nothing may run: {calls:?}");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["ok"], false);
    assert!(r[0]["error"].as_str().unwrap().contains("closing the connection"));
}

#[test]
fn non_request_json_closes_the_connection() {
    for junk in [
        &b"[1,2]\n{\"method\":\"a\"}\n"[..],
        b"{\"id\":1}\n{\"method\":\"a\"}\n",
        b"{\"method\":5}\n{\"method\":\"a\"}\n",
        b"\xff\xfe\n{\"method\":\"a\"}\n",
    ] {
        let (r, calls) = run(junk);
        assert!(calls.is_empty());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["ok"], false);
    }
}

#[test]
fn a_request_before_junk_still_runs() {
    let (r, calls) = run(b"{\"method\":\"a\"}\nGET / HTTP/1.1\n{\"method\":\"b\"}\n");
    assert_eq!(calls, ["a"]);
    assert_eq!(r.len(), 2);
    assert_eq!(r[1]["ok"], false);
}

#[test]
fn overlong_line_is_refused_without_buffering_it_all() {
    // An endless line without a newline: reading stops after MAX_LINE + 1 bytes.
    let mut ran = false;
    let r = serve_plain(std::io::repeat(b'x'), |_, _| {
        ran = true;
        None
    });
    assert!(!ran);
    assert!(r[0]["error"].as_str().unwrap().contains("longer than"));
}

#[test]
fn line_at_the_limit_is_accepted() {
    let mut buf = Vec::new();
    let line = vec![b'a'; 10];
    let mut input = line.clone();
    input.push(b'\n');
    assert_eq!(read_bounded_line(&mut &input[..], &mut buf, 10), Ok(true));
    assert_eq!(buf, line);
    assert!(read_bounded_line(&mut &[b'a'; 11][..], &mut buf, 10).is_err());
}
