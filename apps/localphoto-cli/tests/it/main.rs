//! The integration tests, one module per file, linked into one test binary.

mod cli;
mod connect;
mod mcp_shutdown;
mod mold;

/// The program as nobody's: it finds no settings, model, library, picture or card of the person at the
/// computer, and no token. A test that needs one of these names a folder of its own.
fn program() -> std::process::Command {
    let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_localphoto-cli"));
    for chosen in [
        "LOCALPHOTO_CONTROL_TOKEN",
        "LOCALPHOTO_LIBRARY",
        "LOCALPHOTO_FACE_MODELS",
        "LOCALPHOTO_DENOISE_MODELS",
        "LOCALPHOTO_DENOISE_URL",
        "LOCALPHOTO_SAM3_DIR",
        "LOCALPHOTO_CAMERA_PROFILES",
    ] {
        program.env_remove(chosen);
    }
    // Never made: the program only looks there.
    let nowhere = std::env::temp_dir().join(format!("localphoto-cli-test-no-home-{}", std::process::id()));
    for home in ["HOME", "USERPROFILE", "LOCALPHOTO_DEVICE_ROOTS"] {
        program.env(home, &nowhere);
    }
    // Set and empty is no settings folder at all.
    program.env("LOCALPHOTO_CONFIG_DIR", "").env("LOCALPHOTO_NO_PREFS", "1");
    program
}
