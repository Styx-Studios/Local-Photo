//! The integration tests, one module per file, linked into one test binary.

mod control_channel;
#[cfg(all(unix, not(target_os = "macos")))]
mod no_display;
#[cfg(windows)]
mod opengl_probe;
