//! The control channel's arguments: its port (`--control`, `LOCALPHOTO_CONTROL_PORT`), its token
//! (`--control-token`) and the options nobody knows. All are decided once the whole command line is
//! read, so `--help` and `--version` win, and before anything is opened: an app asked for a control
//! channel doesn't run without it. No message repeats a value, which may be a token in the wrong
//! place: an argument that isn't text at all is only counted ([`text_args`]).

use std::ffi::OsString;

use craft_mcp::control_auth::{TOKEN_FILE_FLAG, TOKEN_FLAG, Token, take_token_flag};

/// The arguments that are text, and the error for the first one that isn't (a file name of another
/// encoding on Linux, half a character on Windows). `std::env::args` would panic on it, printing it.
pub fn text_args(args: impl Iterator<Item = OsString>) -> (Vec<String>, Option<String>) {
    let mut error = None;
    let text = args.enumerate().filter_map(|(i, arg)| {
        let text = arg.into_string().ok();
        if text.is_none() {
            error.get_or_insert_with(|| format!("argument {} is not valid Unicode text", i + 1));
        }
        text
    });
    (text.collect(), error)
}

/// `--control PORT` or `--control=PORT`, given at most once.
#[derive(Default)]
pub struct ControlArg(Option<Result<u16, String>>);

impl ControlArg {
    /// Whether `arg` is `--control`. The next argument is its port whatever it is.
    pub fn consume(&mut self, arg: &str, args: &mut impl Iterator<Item = String>) -> bool {
        let value = match arg.split_once('=') {
            None if arg == "--control" => args.next(),
            Some(("--control", value)) => Some(value.to_owned()),
            _ => return false,
        };
        self.0 = Some(match self.0 {
            None => port("--control", value.as_deref()),
            Some(_) => Err("--control given twice".into()),
        });
        true
    }

    /// The port, once every argument is read; `None` when it wasn't given.
    pub fn port(self) -> Result<Option<u16>, String> {
        self.0.transpose()
    }
}

/// `LOCALPHOTO_CONTROL_PORT`, for when `--control` isn't given: unset or empty is no control channel,
/// anything else must be a port.
fn env_control_port(value: Option<OsString>) -> Result<Option<u16>, String> {
    match value {
        Some(v) if !v.is_empty() => port("LOCALPHOTO_CONTROL_PORT", v.to_str()).map(Some),
        _ => Ok(None),
    }
}

/// `--control-token`, taken out of `args`, and the other arguments. When it is wrong (no value, too
/// short, given twice) the arguments come back whole, so that `--help` and `--version` among them
/// still win; [`control_channel`] then reports it.
pub fn split_token(args: Vec<String>) -> (Result<Option<Token>, String>, Vec<String>) {
    match take_token_flag(args.clone()) {
        Ok((token, rest)) => (Ok(token), rest),
        Err(e) => (Err(e), args),
    }
}

/// Why the app doesn't start with `arg`, when it is an option (`--…`) nobody took. Only the option's
/// name is said, up to its first `=`. A file with such a name is given as `./--name`.
pub fn unknown_option(arg: &str) -> Option<String> {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    match name {
        // Still among the arguments: `split_token` has what is wrong with it.
        TOKEN_FLAG => None,
        TOKEN_FILE_FLAG => Some(format!("{name} is an option of `localphoto-cli`: the app takes --control-token or LOCALPHOTO_CONTROL_TOKEN")),
        _ => name.starts_with("--").then(|| format!("unknown option `{name}`")),
    }
}

/// The control channel to open, if any: its port (`--control`'s, else `LOCALPHOTO_CONTROL_PORT`'s, in
/// `env`) and the token chosen for it. A token without a port is an error, not ignored.
pub fn control_channel(
    port: Result<Option<u16>, String>,
    env: Option<OsString>,
    token: Result<Option<Token>, String>,
) -> Result<Option<(u16, Option<Token>)>, String> {
    let port = match port? {
        Some(port) => Some(port),
        None => env_control_port(env)?,
    };
    match (port, token?) {
        (Some(port), token) => Ok(Some((port, token))),
        (None, Some(_)) => Err(format!("{TOKEN_FLAG} is the control channel's token: start the app with --control PORT")),
        (None, None) => Ok(None),
    }
}

/// A port from 1 to 65535 (the server would listen on 0's random port without saying which).
fn port(name: &str, value: Option<&str>) -> Result<u16, String> {
    value.and_then(|v| v.trim().parse().ok()).filter(|&p| p != 0).ok_or_else(|| format!("{name} needs a port number from 1 to 65535"))
}

#[cfg(test)]
mod tests;
