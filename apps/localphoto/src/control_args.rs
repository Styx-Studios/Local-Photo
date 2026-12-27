//! The control channel's arguments: its port (`--control`, `LOCALPHOTO_CONTROL_PORT`), its token
//! (`--control-token`) and the options nobody knows. All are decided once the whole command line is
//! read, so `--help` and `--version` win, and before anything is opened: an app asked for a control
//! channel doesn't run without it. No message repeats a value, which may be a token in the wrong
//! place: an argument that isn't text at all is only counted ([`CommandLine`]).

use std::ffi::OsString;

use craft_mcp::control_auth::{TOKEN_FILE_FLAG, TOKEN_FLAG, Token, option_name, take_token_flag};

/// The arguments, split at the first `--`: what follows it is files, whatever their names.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CommandLine {
    /// Options, their values and files.
    pub args: Vec<String>,
    /// The files after `--`.
    pub files: Vec<String>,
    /// Why the app doesn't start, for the first argument that isn't text (a file name of another encoding on
    /// Linux, half a character on Windows). `std::env::args` would panic on it, printing it.
    pub not_text: Option<String>,
}

impl CommandLine {
    /// The program's arguments, without its name.
    pub fn new(args: impl IntoIterator<Item = OsString>) -> Self {
        let mut line = Self::default();
        let mut options_ended = false;
        for (i, arg) in args.into_iter().enumerate() {
            match arg.into_string() {
                Ok(arg) if !options_ended && arg == "--" => options_ended = true,
                Ok(arg) if options_ended => line.files.push(arg),
                Ok(arg) => line.args.push(arg),
                Err(_) => {
                    line.not_text.get_or_insert_with(|| format!("argument {} is not valid Unicode text", i + 1));
                }
            }
        }
        line
    }
}

/// `args`, a whole command line, without `--control-token` and its value: for this app started again, which gets
/// the token through the variable.
pub fn without_token(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut kept = Vec::new();
    let (mut value_next, mut options_ended) = (false, false);
    for arg in args {
        if std::mem::take(&mut value_next) {
            continue;
        }
        if !options_ended {
            if arg == TOKEN_FLAG {
                value_next = true;
                continue;
            }
            if arg.to_string_lossy().split_once('=').is_some_and(|(name, _)| name == TOKEN_FLAG) {
                continue;
            }
            options_ended = arg == "--";
        }
        kept.push(arg);
    }
    kept
}

/// Whether a program started the app, and not a person who would read a message box: `args`, the options of the
/// command line, have `--control` or `--control-token`, whatever comes with them, or the run is one without
/// preferences (`no_prefs`: tests, scripts). `LOCALPHOTO_CONTROL_PORT` alone doesn't say it: set for the whole
/// session, it is there when the person opens the app too.
pub fn started_by_a_program(args: &[String], no_prefs: bool) -> bool {
    no_prefs || args.iter().any(|a| matches!(option_name(a), "--control" | TOKEN_FLAG))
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

/// Why the app doesn't start with `arg`, when it is an option (`--…`) nobody took. Only the option's name is said
/// ([`option_name`]), never what came with it. A file with such a name is given after `--`, or as `./--name`.
pub fn unknown_option(arg: &str) -> Option<String> {
    // Still among the arguments: `split_token` has what is wrong with it.
    if arg == TOKEN_FLAG || arg.strip_prefix(TOKEN_FLAG).is_some_and(|rest| rest.starts_with('=')) {
        return None;
    }
    // A token flag short of a `-` would be read as a file, and its value end up in what is said of that file.
    let name = option_name(arg);
    let token = |flag: &str| name.starts_with('-') && letters(name).eq_ignore_ascii_case(&letters(flag));
    if !arg.starts_with("--") && !token(TOKEN_FLAG) && !token(TOKEN_FILE_FLAG) {
        return None;
    }
    Some(match name {
        TOKEN_FLAG => format!("{TOKEN_FLAG} takes its value as the next argument, or after `=`"),
        TOKEN_FILE_FLAG => format!("{name} is an option of `localphoto-cli`: the app takes --control-token or LOCALPHOTO_CONTROL_TOKEN"),
        _ => format!("unknown option `{name}`"),
    })
}

fn letters(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '-' | '_')).collect()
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
