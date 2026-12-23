//! Loopback JSON-lines control server: one request per line, one reply per line.
//! This is the transport the MCP server (`localphoto-cli mcp --connect`) wraps.
//!
//! Reaching the port is not enough to drive the window: every connection goes through the suite's
//! gate (`craft_mcp::control_auth::Gate`), and its first line must be
//! `{"id":…,"method":"auth","params":{"token":"…"}}` with the run's token. One that doesn't send it
//! is answered `authentication required` (or `busy`, when the places are taken) and closed before
//! anything it sent runs. The token is `--control-token`'s, else `LOCALPHOTO_CONTROL_TOKEN`'s, else a
//! random one written to `control-<port>.token` in the user's folder ([`Control::open`]); without a
//! token the channel does not open. The accept loop and the handshake are the suite's; what follows
//! the token is this file's.
//!
//! The server only ever reads requests: a line that is not a JSON object with a string `method`
//! (an HTTP request line, a stray `nc`, binary junk) gets one error reply and the connection is
//! closed, so nothing after it is executed. Lines are bounded ([`MAX_LINE`]) and so is the number of
//! open connections ([`MAX_CONNECTIONS`]); junk never reaches the UI thread. See
//! `docs/control-protocol.md`.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use craft_mcp::control_auth::{AcceptLoop, AuthLimits, ChannelName, Gate, GateEvent, ServerToken, Token};
use localphoto_ui_egui::ControlRequest;
use serde_json::{Value, json};

/// The channel's name in the suite's scheme: it names the token folder (`.localphoto`,
/// `localphoto`) and the variable a chosen token may come from (`LOCALPHOTO_CONTROL_TOKEN`).
/// `localphoto-cli` has the same one.
const CHANNEL: &str = "localphoto";
/// Longest accepted request line (bytes, without the newline). Requests are small JSON objects;
/// anything longer is refused and the connection closed.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// Authenticated connections served at once; a further one is told `busy` and closed.
pub const MAX_CONNECTIONS: usize = 16;

/// Five minutes allows pauses between automation commands without retaining abandoned slots forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long a client may take to read what one write sends it.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a request waits for its reply.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);
/// A request the app has not picked up while its window drew no frame for this long is given up: the
/// window is not being redrawn (on Wayland, a window on a hidden workspace or minimized gets no
/// frame callbacks, so the app's loop is paused: issue #718).
const NO_FRAMES_AFTER: Duration = Duration::from_secs(5);

/// The reply for a request given up because the app drew no frames.
pub const HIDDEN_WINDOW_ERROR: &str = "the app drew no frame for 5 s, so the request was not run: its window is probably not visible \
(on Wayland a window on a hidden workspace or minimized is not redrawn, which pauses the app). Bring the window on screen and send it again";
/// The reply for a request that came while the app was starting and waited [`REPLY_TIMEOUT`] in vain.
pub const NO_WINDOW_ERROR: &str = "the app is still starting: its window did not open within 60 s, so the request was not run. Send it again \
once the window is open";

/// [`CHANNEL`] as the suite's [`ChannelName`].
pub fn channel_name() -> Result<ChannelName, String> {
    ChannelName::new(CHANNEL)
}

/// A program this app starts, kept from the control token's variable. Every program but the app itself
/// ([`Handle::hand_over`]) is started through here.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    hide_token(&mut command);
    command
}

/// Keep the control token's variable out of `command`. `main` has already taken it out of the
/// environment; this holds even if something puts it back.
fn hide_token(command: &mut Command) {
    // A constant name: never refused.
    if let Ok(name) = channel_name() {
        command.env_remove(name.env_var());
    }
}

/// The gate's limits: the suite's own, with this server's [`MAX_CONNECTIONS`] and timeouts.
fn auth_limits() -> AuthLimits {
    AuthLimits { max_authenticated: MAX_CONNECTIONS, idle_timeout: Some(IDLE_TIMEOUT), write_timeout: Some(WRITE_TIMEOUT), ..AuthLimits::default() }
}

/// The open channel: the accept loop and the run's token. Field order is drop order: the loop
/// stops before the token file goes.
struct Open {
    _accepting: AcceptLoop,
    _token: ServerToken,
}

/// The app's control channel, open or not. `main` keeps it: dropping it closes the channel, which
/// stops the accept loop, closes the port and removes the token file. A path that ends the process
/// without coming back to `main` closes it through a [`Handle`]. When the process is killed, or the
/// session ends under it, the file stays until the next run on the same port replaces it.
pub struct Control(Handle);

/// Closes the channel from wherever the process is about to end.
#[derive(Clone, Default)]
pub struct Handle {
    open: Arc<Mutex<Option<Open>>>,
    /// What `main` took out of the environment, for an app that takes this one's place.
    variable: Option<OsString>,
}

impl Handle {
    /// Stop the accept loop and remove the token file. Nothing to do when it is closed already.
    pub fn close(&self) {
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner).take();
        // Outside the lock: the stop waits for the loop's thread.
        drop(open);
    }

    /// Give the channel up to `command`, this app started again with the same arguments: the port
    /// and the token file are let go, and the token's variable is handed on.
    pub fn hand_over(&self, command: &mut Command) {
        self.close();
        if let (Some(value), Ok(name)) = (&self.variable, channel_name()) {
            command.env(name.env_var(), value);
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Control {
    /// A closed channel. `variable` is the value of `LOCALPHOTO_CONTROL_TOKEN`, which `main` took out
    /// of the environment first thing; it is looked at only when the channel opens without a flag.
    pub fn new(variable: Option<OsString>) -> Self {
        Self(Handle { open: Arc::default(), variable })
    }

    pub fn handle(&self) -> Handle {
        self.0.clone()
    }

    /// Listen on `127.0.0.1:port` with the run's token: `flag` (`--control-token`), else the variable
    /// (an invalid one is an error naming it), else a generated one written to the user's folder.
    /// Connections are authenticated from now on; their requests wait for the window
    /// ([`Requests::attach`]). Fails when the port stays taken for `patience`, and when no token can
    /// be set up: the channel never opens without one.
    pub fn open(&self, port: u16, flag: Option<Token>, patience: Duration) -> Result<Requests, String> {
        let name = channel_name()?;
        let variable = self.0.variable.clone();
        if flag.is_none() {
            // Before the port is taken; `establish` reads it the same way.
            name.token_from_variable(variable.clone()).map_err(|e| no_token(port, &e))?;
        }
        let listener = bind(port, patience)?;
        self.serve(listener, auth_limits(), |listener| ServerToken::establish_with_variable(&name, listener, flag, variable))
    }

    /// [`Control::open`] on a bound `listener`, with the token set up by `establish` (tests: short
    /// limits, and a temporary folder instead of the user's own).
    fn serve(
        &self,
        listener: TcpListener,
        limits: AuthLimits,
        establish: impl FnOnce(&TcpListener) -> std::io::Result<ServerToken>,
    ) -> Result<Requests, String> {
        let port = listener.local_addr().map_err(|e| format!("control listener: {e}"))?.port();
        // The listener is dropped (the port closed) when this fails.
        let token = establish(&listener).map_err(|e| no_token(port, &e))?;
        for stale in token.stale_files() {
            // A file an earlier run left, which a client may still read; never a token.
            log::warn!("{stale}");
        }
        let (tx, requests) = channel::<ControlRequest>();
        let ui: Arc<OnceLock<egui::Context>> = Arc::default();
        let idle = limits.idle_timeout;
        let gate = Gate::with_limits(token.token().clone(), limits).on_event(reporter());
        let (refusing, window) = (gate.clone(), Arc::clone(&ui));
        let accepting = gate
            .spawn(listener, move |reader, stream| {
                serve_connection(&refusing, reader, stream, idle, |method, params| {
                    let (req, rrx) = ControlRequest::new(method, params);
                    let state = Arc::clone(&req.state);
                    tx.send(req).ok()?;
                    let wake = || {
                        if let Some(ctx) = window.get() {
                            ctx.request_repaint();
                        }
                    };
                    wake();
                    let frames = || window.get().map(egui::Context::cumulative_pass_nr);
                    Some(await_reply(&rrx, &state, frames, wake, NO_FRAMES_AFTER, REPLY_TIMEOUT))
                });
            })
            .map_err(|e| format!("cannot start the control listener: {e}"))?;
        // The log goes to standard error and to the log file: the Windows build has only the file. (Not
        // `eprintln!`, which panics when the write fails.) It says where the token is, never the token.
        log::info!("control server listening on 127.0.0.1:{port}");
        match token.file() {
            Some(file) => log::info!("control token in {}", file.display()),
            None => log::info!("control token chosen with --control-token or LOCALPHOTO_CONTROL_TOKEN"),
        }
        *self.0.open.lock().unwrap_or_else(PoisonError::into_inner) = Some(Open { _accepting: accepting, _token: token });
        Ok(Requests { requests, ui })
    }
}

/// The requests of an open channel, before the window exists to answer them.
pub struct Requests {
    requests: Receiver<ControlRequest>,
    ui: Arc<OnceLock<egui::Context>>,
}

impl Requests {
    /// Wake `ctx` for every request from now on, and once now for those that came earlier; the
    /// window's frames answer what the receiver holds.
    pub fn attach(self, ctx: &egui::Context) -> Receiver<ControlRequest> {
        // Set once: `attach` consumes the only `Requests` of the channel.
        let _ = self.ui.set(ctx.clone());
        ctx.request_repaint();
        self.requests
    }
}

/// Why the channel has no token for `port`: it stays closed.
fn no_token(port: u16, why: &dyn std::fmt::Display) -> String {
    format!("cannot set up the control token for 127.0.0.1:{port}: {why} (the control channel stays closed)")
}

/// Listen on `127.0.0.1:port`, trying again for `patience` while the port is taken.
fn bind(port: u16, patience: Duration) -> Result<TcpListener, String> {
    let start = Instant::now();
    loop {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && start.elapsed() < patience => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("control server failed to bind 127.0.0.1:{port}: {e} (choose another port)")),
        }
    }
}

/// The gate's callback: what the user needs to hear (the listener failing, the machine out of
/// threads), handed to a thread of its own that logs it. The callback runs on the gate's threads,
/// the accepting one included, and the log writes to standard error, which blocks when that is a
/// full pipe: so it only `try_send`s to a bounded channel, dropping the line when it is full, and
/// never panics. Floods and handshakes are routine and not logged. The thread ends with the gate.
fn reporter() -> impl Fn(GateEvent) + Send + Sync + 'static {
    let (report, reports) = sync_channel::<String>(64);
    let logging = std::thread::Builder::new().name("control-log".into()).spawn(move || {
        for line in reports {
            log::warn!("control server: {line}");
        }
    });
    // No thread: the receiver is gone and every `try_send` fails; nothing is logged.
    drop(logging);
    move |event| {
        let worth_saying = match &event {
            GateEvent::AcceptFailed { retry_in, .. } => !retry_in.is_zero(),
            GateEvent::NoThread { .. } => true,
            _ => false,
        };
        if worth_saying {
            // Full or closed: the line is dropped rather than waited for.
            let _ = report.try_send(format!("{event:?}"));
        }
    }
}

/// Wait for a request's reply. While the app has not picked the request up and `frames` (its
/// window's frame counter) stands still for `no_frames`, the request is abandoned (it will not run
/// late) and the reply says why; a request the app is running gets the whole `timeout`. So does one
/// that came before the window (`frames` is `None`): opening a large library is not a window that
/// stopped drawing.
fn await_reply(
    rrx: &Receiver<Value>,
    state: &std::sync::atomic::AtomicU8,
    frames: impl Fn() -> Option<u64>,
    wake: impl Fn(),
    no_frames: Duration,
    timeout: Duration,
) -> Value {
    let start = Instant::now();
    let slice = (no_frames / 10).max(Duration::from_millis(1));
    let (mut last, mut since) = (frames(), Instant::now());
    loop {
        match rrx.recv_timeout(slice) {
            Ok(v) => return v,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return json!({"ok": false, "error": "the app dropped the request"}),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        let now = frames();
        if now.is_none() || now != last {
            (last, since) = (now, Instant::now());
        }
        let taken = state.load(std::sync::atomic::Ordering::SeqCst) == localphoto_ui_egui::control::TAKEN;
        if !taken && since.elapsed() >= no_frames && ControlRequest::abandon(state) {
            return json!({"ok": false, "error": HIDDEN_WINDOW_ERROR});
        }
        if start.elapsed() >= timeout {
            // not run yet: make sure it never is; already running: it may still finish
            let withdrawn = ControlRequest::abandon(state);
            return json!({"ok": false, "error": if withdrawn && last.is_none() { NO_WINDOW_ERROR } else { "timeout" }});
        }
        wake();
    }
}

/// One parsed line.
enum Line {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Blank,
    /// Not a request: reply with this error and close the connection.
    Reject(String),
}

fn parse_line(bytes: &[u8]) -> Line {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Line::Reject("not a control request (invalid UTF-8); closing the connection".into());
    };
    let text = text.trim();
    if text.is_empty() {
        return Line::Blank;
    }
    let msg = match serde_json::from_str::<Value>(text) {
        Ok(v) => v,
        Err(e) => return Line::Reject(format!("bad JSON ({e}); expected one JSON request object per line; closing the connection")),
    };
    let Some(obj) = msg.as_object() else {
        return Line::Reject("not a control request (expected a JSON object); closing the connection".into());
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Line::Reject("not a control request (missing string `method`); closing the connection".into());
    };
    Line::Request {
        id: obj.get("id").cloned().unwrap_or(Value::Null),
        method: method.to_string(),
        params: obj.get("params").cloned().unwrap_or(json!({})),
    }
}

/// Read one `\n`-terminated line of at most `max` bytes into `buf` (newline stripped).
/// `Ok(false)` at end of stream; `Err` when the line is too long or the read fails.
fn read_bounded_line(reader: &mut impl BufRead, buf: &mut Vec<u8>, max: usize) -> Result<bool, String> {
    buf.clear();
    // `take` bounds the bytes buffered for one line: a peer can't make us allocate more than `max`.
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let n = reader.take(limit).read_until(b'\n', buf).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "control connection idle read timed out; closing the connection".to_string(),
        _ => e.to_string(),
    })?;
    if n == 0 {
        return Ok(false);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        return Ok(true);
    }
    if buf.len() > max {
        return Err(format!("request line longer than {max} bytes; closing the connection"));
    }
    // Last line without a newline, then end of stream.
    Ok(true)
}

/// Serve one authenticated client until it leaves, the app does, or it sends what is not a request.
///
/// Reads and writes go through the one `stream` (`&TcpStream` is `Read` and `Write`), not the pair
/// the gate hands over: on Windows `reader`'s socket, a `try_clone`, is an inheritable handle, so
/// every program the app starts while a client is connected (a link in the browser, Show in
/// Explorer, an external editor) would keep a copy of the connection, and the client would see the
/// app close only when that program exits.
fn serve_connection(
    gate: &Gate,
    reader: BufReader<TcpStream>,
    mut stream: TcpStream,
    idle: Option<Duration>,
    handle: impl FnMut(String, Value) -> Option<Value>,
) {
    // What came with the handshake and is already out of the socket.
    let early = reader.buffer().to_vec();
    drop(reader);
    // The gate set it on `reader`'s handle; on Windows the two don't share it.
    if let Err(e) = stream.set_read_timeout(idle) {
        log::warn!("control connection closed: could not set its idle timeout: {e}");
        return;
    }
    let refused = serve_lines(&mut BufReader::new(early.as_slice().chain(&stream)), &mut &stream, handle);
    if let Some(why) = refused
        && let Ok(copy) = stream.try_clone()
    {
        // A copy again, for the moment it takes to say why and let the client read it.
        gate.refuse_and_close(&mut BufReader::new(copy), &mut stream, &why);
    }
    // Ends the connection itself, not just this handle: a program started during the handshake has
    // a copy too. Fails when the client is gone.
    let _ = stream.shutdown(Shutdown::Write);
}

/// Serve requests from `reader`, answering on `out`, until the peer closes, `handle` returns `None`
/// (app gone), or a line is not a request: then the reason to refuse it with comes back, and nothing
/// after it is read. `handle` gets `(method, params)` and returns the reply object (the request's
/// `id` is added here).
fn serve_lines<R: Read, W: Write>(reader: &mut BufReader<R>, out: &mut W, mut handle: impl FnMut(String, Value) -> Option<Value>) -> Option<String> {
    let mut buf = Vec::new();
    loop {
        match read_bounded_line(reader, &mut buf, MAX_LINE) {
            Ok(false) => return None,
            Err(e) => return Some(e),
            Ok(true) => {}
        }
        match parse_line(&buf) {
            Line::Blank => {}
            Line::Reject(e) => return Some(e),
            Line::Request { id, method, params } => {
                let mut r = handle(method, params)?;
                if let Some(o) = r.as_object_mut() {
                    o.insert("id".into(), id);
                }
                if writeln!(out, "{r}").and_then(|()| out.flush()).is_err() {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests;
