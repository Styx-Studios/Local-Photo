//! The program started as `craft_platform::graphics` starts it to try the OpenGL driver: a copy with
//! `--probe-opengl-driver` alone on its command line. It answers in one line and ends, having done nothing
//! else of `main`.
//!
//! No window may ever open here, not even with a `main` that forgets the probe: the program is run only once
//! its source has the probe as its first statement, and to a `main` without it the argument is an unknown
//! option, refused before anything with an effect.

use std::io::Read as _;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use craft_mcp::control_auth::testing::TestTokenDir;

/// `craft_platform` doesn't publish the text of its answers, only what every one of them begins with.
const ANSWER: &str = "craft-opengl-probe:";
/// The copy ends by itself in 15 s, with a driver that hangs.
const DEADLINE: Duration = Duration::from_secs(20);

/// The copy, ended whatever becomes of the test.
struct Copy(Child);

impl Drop for Copy {
    fn drop(&mut self) {
        if let Err(why) = self.0.kill().and_then(|()| self.0.wait().map(drop)) {
            eprintln!("the copy could not be ended: {why}");
        }
    }
}

#[test]
fn the_copy_that_tries_the_opengl_driver_answers_and_does_nothing_else() {
    // Before the program is run at all.
    assert_eq!(craft_platform::graphics::main_answers_first(include_str!("../../src/main.rs")), Ok(()));
    let tmp = TestTokenDir::new("opengl").unwrap();
    // A standard error that goes nowhere would have a refused start say so in a message box.
    let mut command = crate::control_channel::app(&tmp, &["--probe-opengl-driver"]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // With settings, so that going past the probe would leave a log; and as in the copy the suite starts.
    command.env_remove("LOCALPHOTO_NO_PREFS").env("CRAFT_OPENGL_PROBE", "1");
    let mut copy = Copy(command.spawn().unwrap());
    let mut stdout = copy.0.stdout.take().unwrap();
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        stdout.read_to_end(&mut said).map(|_| String::from_utf8_lossy(&said).into_owned())
    });
    let started = Instant::now();
    let ended = loop {
        if let Some(status) = copy.0.try_wait().unwrap() {
            break status;
        }
        assert!(started.elapsed() < DEADLINE, "the copy did not end in {DEADLINE:?}");
        std::thread::sleep(Duration::from_millis(20));
    };
    let said = said.join().unwrap().unwrap();
    assert!(said.lines().any(|line| line.starts_with(ANSWER)), "no answer ({ended}): {said:?}");
    assert!(!tmp.path().join("config").exists(), "the copy went on to the settings");
}
