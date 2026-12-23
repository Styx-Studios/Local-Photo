//! The running app that `mcp --connect` and `run --connect` drive, reached through its authenticated
//! control channel with the suite's bridge (`craft_mcp::remote::reach_app_with_variable`).
//!
//! The token is `--control-token`'s or the one in `--control-token-file`'s file, else
//! `LOCALPHOTO_CONTROL_TOKEN`'s, else the one the app wrote for the port in the user's folder. It
//! goes only to the address given with `--connect`: without it both subcommands are headless here,
//! and nothing is dialed.

use std::ffi::OsString;

use craft_mcp::control_auth::{ChannelName, ClientTokenFlags, ConnectError, TokenSource};
use craft_mcp::remote::{Remote, Target, reach_app_with_variable};

/// The control channel's name in the suite's scheme, the same as the desktop app's: it names the
/// token folder (`.localphoto`, `localphoto`) and the variable (`LOCALPHOTO_CONTROL_TOKEN`).
const CHANNEL: &str = "localphoto";

/// [`CHANNEL`] as the suite's [`ChannelName`].
pub fn channel_name() -> Result<ChannelName, String> {
    ChannelName::new(CHANNEL)
}

/// The token to send to the app, as the command line and the environment give it.
pub struct AppToken {
    flags: ClientTokenFlags,
    /// `flags` once more: the first connection consumes them, and [`AppToken::connect_or_wait`] may
    /// need them again.
    again: ClientTokenFlags,
    /// `LOCALPHOTO_CONTROL_TOKEN`, which `main` took out of the environment.
    variable: Option<OsString>,
}

/// An app that may not be running yet.
pub struct Reached {
    pub app: Remote,
    /// Why it isn't connected; every call tries again.
    pub waiting: Option<String>,
}

impl AppToken {
    /// Take `--control-token` and `--control-token-file` out of `args`; the other arguments come back
    /// in order. The error never repeats a token.
    pub fn take(args: &[String], variable: Option<OsString>) -> Result<(Self, Vec<String>), String> {
        let (flags, rest) = ClientTokenFlags::take(args.to_vec())?;
        let (again, _) = ClientTokenFlags::take(args.to_vec())?;
        Ok((Self { flags, again, variable }, rest))
    }

    /// An error when a token flag was given to a headless session.
    pub fn refuse_headless(&self) -> Result<(), String> {
        self.flags.refuse_if_chosen("a headless session has no control channel")
    }

    /// The app at `addr` (normalized), connected and authenticated.
    pub fn connect(self, addr: &str) -> Result<Remote, String> {
        reach(&channel_name()?, addr, self.flags, self.variable).map_err(|e| format!("Local Photo is not reachable at {addr}: {e}{}", hint(&e, addr)))
    }

    /// [`AppToken::connect`], or the app once it runs: a server that starts before it catches up. An
    /// error that waiting doesn't mend (a token refused or unusable, an address that isn't
    /// loopback, another program at the port) ends it.
    pub fn connect_or_wait(self, addr: &str) -> Result<Reached, String> {
        let name = channel_name()?;
        match reach(&name, addr, self.flags, self.variable.clone()) {
            Ok(app) => Ok(Reached { app, waiting: None }),
            Err(e @ (ConnectError::Address(_) | ConnectError::BadToken(_) | ConnectError::Refused | ConnectError::Foreign(_))) => {
                Err(format!("Local Photo is not reachable at {addr}: {e}"))
            }
            Err(e) => {
                let variable = if self.again.chosen() { None } else { name.token_from_variable(self.variable)? };
                // The app's file is read again on every connection.
                let source = variable.map_or_else(|| self.again.source(&name), TokenSource::Fixed);
                Ok(Reached { app: Remote::lazy_authenticated(addr, source), waiting: Some(format!("{e}{}", hint(&e, addr))) })
            }
        }
    }
}

fn reach(name: &ChannelName, addr: &str, flags: ClientTokenFlags, variable: Option<OsString>) -> Result<Remote, ConnectError> {
    match reach_app_with_variable(name, Some(addr), flags, variable)? {
        Target::App(app) => Ok(app),
        // Never with an address given.
        Target::Headless { why } => Err(ConnectError::Address(why)),
    }
}

/// How to start the app, when it may not be running: nothing listens, or it left no token (a running
/// app whose token was chosen leaves none either).
fn hint(e: &ConnectError, addr: &str) -> String {
    // The whole address when it has no port, so a hint is never built from a guess.
    let port = addr.rsplit_once(':').map_or(addr, |(_, port)| port);
    match e {
        ConnectError::NotListening(_) => format!("; start it with `localphoto --control {port}`"),
        ConnectError::NoToken(_) => format!("; if it is not running, start it with `localphoto --control {port}`"),
        _ => String::new(),
    }
}
