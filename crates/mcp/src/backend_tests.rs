//! What a call to the app ends in, through [`Remote`] over the suite's bridge, against a stand-in app
//! behind the suite's gate. Each test chooses its token: nothing reads the user's profile or
//! `LOCALPHOTO_CONTROL_TOKEN`.

use std::io::{BufRead, Write};
use std::net::{Shutdown, TcpListener};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use craft_mcp::control_auth::{AcceptLoop, AuthLimits, Gate, Token, TokenSource};
use serde_json::json;

use super::*;

/// What the stand-in app does with one request, given how many came before it: the bytes it writes
/// back, and whether it then closes.
type Answer = dyn Fn(&Value, usize) -> (Vec<u8>, bool) + Send + Sync;

/// An app that notes the ids of the requests it reads, over all its connections.
struct App {
    addr: String,
    token: Token,
    seen: Arc<Mutex<Vec<u64>>>,
    _accepting: AcceptLoop,
}

impl App {
    fn start(answer: Box<Answer>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let token = Token::generate().unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let ids = Arc::clone(&seen);
        let limits = AuthLimits { refused_grace: Duration::from_millis(50), ..AuthLimits::default() };
        let accepting = Gate::with_limits(token.clone(), limits)
            .spawn(listener, move |mut reader, mut writer| {
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let before = {
                        let mut ids = ids.lock().unwrap();
                        ids.push(request["id"].as_u64().unwrap());
                        ids.len() - 1
                    };
                    let (bytes, close) = answer(&request, before);
                    writer.write_all(&bytes).unwrap();
                    if close {
                        writer.shutdown(Shutdown::Write).unwrap();
                        return;
                    }
                    line.clear();
                }
            })
            .unwrap();
        Self { addr, token, seen, _accepting: accepting }
    }

    fn connect(&self) -> Remote {
        Remote::new(craft_mcp::remote::Remote::connect_authenticated(&self.addr, TokenSource::Fixed(self.token.clone())).unwrap())
    }

    /// The ids of the requests read, also a little later: a call sent again would show.
    fn seen(&self) -> Vec<u64> {
        std::thread::sleep(Duration::from_millis(200));
        self.seen.lock().unwrap().clone()
    }
}

/// One call answered with exactly `reply`, after which the app closes; what it ended in.
fn ends_in(reply: &[u8]) -> Result<Value, String> {
    let bytes = reply.to_vec();
    let app = App::start(Box::new(move |_, _| (bytes.clone(), true)));
    let result = app.connect().call("engine.execute", json!({"command": "edit.undo"}));
    assert_eq!(app.seen(), [1], "the request was sent again");
    result
}

#[test]
fn a_reply_that_cannot_be_trusted_leaves_the_outcome_unknown_and_is_not_resent() {
    let _serial = crate::serial_sockets_and_children();
    for reply in [
        &b"{\"id\":999,\"ok\":true,\"result\":\"unrelated\"}\n"[..],
        b"{\"id\":999,\"ok\":false,\"error\":\"unrelated\"}\n",
        b"{\"id\":\"1\",\"ok\":true,\"result\":7}\n",
        b"{\"ok\":true,\"result\":7}\n",
        b"{\"id\":1,\"ok\":tr",
        b"not JSON\n",
        b"[]\n",
        b"\xff\n",
        // The app went away before answering.
        b"",
    ] {
        let e = ends_in(reply).unwrap_err();
        assert!(e.contains("may have completed"), "{}: {e}", String::from_utf8_lossy(reply));
    }
}

#[test]
fn replies_and_errors_are_the_apps() {
    let _serial = crate::serial_sockets_and_children();
    assert_eq!(ends_in(b"{\"id\":1,\"ok\":true,\"result\":7}\n"), Ok(json!(7)));
    assert_eq!(ends_in(b"{\"id\":1,\"ok\":true,\"result\":null}\r\n"), Ok(Value::Null));
    assert_eq!(ends_in(b"{\"id\":1,\"ok\":false,\"error\":\"unknown command\"}\n"), Err("unknown command".into()));
    // A refusal without an id: the app ran nothing.
    let e = ends_in(b"{\"ok\":false,\"error\":\"request line too long\"}\n").unwrap_err();
    assert!(e.contains("request line too long") && e.contains("nothing was run"), "{e}");
}

#[test]
fn calls_share_a_connection_until_the_app_closes_it() {
    let _serial = crate::serial_sockets_and_children();
    let result = |request: &Value, n: usize| format!("{}\n", json!({"id": request["id"], "ok": true, "result": n})).into_bytes();
    // The app closes after the second answer, as when it restarts; with a word nobody asked for, as
    // when a connection stays idle too long.
    let app = App::start(Box::new(move |request, n| {
        let mut bytes = result(request, n);
        if n == 1 {
            bytes.extend_from_slice(b"{\"ok\":false,\"error\":\"control connection idle read timed out; closing the connection\"}\n");
        }
        (bytes, n == 1)
    }));
    let mut remote = app.connect();
    for n in 0..2 {
        assert_eq!(remote.call("engine.commands", json!({})), Ok(json!(n)));
    }
    std::thread::sleep(Duration::from_millis(200));
    // On a new connection, each command once.
    assert_eq!(remote.call("engine.execute", json!({"command": "edit.undo"})), Ok(json!(2)));
    assert_eq!(app.seen(), [1, 2, 3]);
}

#[test]
fn unreachable_app_is_reported() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    drop(listener);
    let nobody = craft_mcp::remote::Remote::lazy_authenticated(&addr, TokenSource::Fixed(Token::generate().unwrap()));
    let e = Remote::new(nobody).call("engine.commands", json!({})).unwrap_err();
    assert!(e.contains("not reachable") && e.contains("nothing was sent"), "{e}");
}
