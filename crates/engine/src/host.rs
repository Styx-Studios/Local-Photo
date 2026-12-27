//! Whether this process is the app or its command line, run by the person, or something else (a test, a
//! benchmark).
//!
//! The settings folder, the Pictures folder and the cards that are in belong to the person at the computer. A
//! process finds none of them until its `main` calls [`connect`], so no test reads or writes them by accident:
//! [`crate::config::config_dir`], [`crate::library::default_dir`], [`home_dir`] and [`crate::devices`] all ask
//! here. A folder named by a variable (`LOCALPHOTO_CONFIG_DIR`, `LOCALPHOTO_LIBRARY`…) was chosen for this
//! run, so it is used either way.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static CONNECTED: AtomicBool = AtomicBool::new(false);

/// Lets this process use the person's own folders and devices, from here on. Only the `main` of a program
/// they run calls it (`crates/ui-egui/src/system_tests.rs` checks).
pub fn connect() {
    CONNECTED.store(true, Ordering::Relaxed);
}

/// Whether [`connect`] was called.
pub fn connected() -> bool {
    CONNECTED.load(Ordering::Relaxed)
}

/// The person's home folder: `%USERPROFILE%` on Windows (else `HOME`), `$HOME` elsewhere. `None` when the
/// system names none, and in a process that is not [`connect`]ed.
pub fn home_dir() -> Option<PathBuf> {
    if !connected() {
        return None;
    }
    let var = |name| std::env::var_os(name).filter(|dir| !dir.is_empty()).map(PathBuf::from);
    if cfg!(windows) { var("USERPROFILE").or_else(|| var("HOME")) } else { var("HOME") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What keeps every test of the workspace away from the person's files.
    #[test]
    fn a_test_has_no_home_no_settings_and_no_library_of_the_persons() {
        assert!(!connected());
        assert_eq!(home_dir(), None);
        for (var, found) in [
            ("LOCALPHOTO_CONFIG_DIR", crate::config::config_dir()),
            ("LOCALPHOTO_LIBRARY", crate::library::default_dir()),
            ("LOCALPHOTO_CAMERA_PROFILES", crate::camera_profiles::dir()),
        ] {
            assert!(std::env::var_os(var).is_some() || found.is_none(), "{var}: {found:?}");
        }
        if std::env::var_os("LOCALPHOTO_DEVICE_ROOTS").is_none() {
            assert_eq!(crate::devices::devices_now(), []);
        }
    }
}
