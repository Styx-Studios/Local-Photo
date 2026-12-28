//! `localphoto` where there is no display to open a window on: a text console, or SSH.

use craft_mcp::control_auth::testing::TestTokenDir;

use crate::control_channel::{app, ends, held_port};

/// It says so and ends. No renderer is to blame: the app does not start itself again with the next one, and the first
/// start with a display finds nothing noted against the one it begins with.
#[test]
fn without_a_display_the_app_says_so_and_blames_no_renderer() {
    let tmp = TestTokenDir::new("no-display").unwrap();
    let (held, port) = held_port();
    drop(held);
    // (`--control`: a program started it, so the reason goes to standard error and not to a box)
    let mut cmd = app(&tmp, &["--control", &port]);
    for variable in ["LOCALPHOTO_NO_PREFS", "DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
        cmd.env_remove(variable);
    }
    let out = ends(&mut cmd);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("DISPLAY is set"), "{stderr}");
    let config = tmp.path().join("config");
    // (the start got as far as the renderers: its record is there)
    assert!(config.join("logs/graphics.log").exists(), "{stderr}");
    let left: Vec<_> = std::fs::read_dir(&config).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!left.iter().any(|name| name.starts_with("window-")), "{left:?}");
}
