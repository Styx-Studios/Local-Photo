//! Downloading the SAM 3 model, only when the user asked for it. The downloader itself (mirrors,
//! resuming, checks, the pure-Rust HTTPS client) is the `localphoto-fetch` crate; this module
//! says what SAM 3 needs and where it may come from.
//!
//! The weights are never part of Local Photo (SAM License, see docs/ai-masks.md), and Local Photo's
//! own releases do not mirror them (docs/downloads.md says why): [`DEFAULT_MIRRORS`] is empty, so
//! the app downloads them only from a location the user configured, or the user puts the files in
//! the model folder.

pub use localphoto_fetch::*;

use std::path::Path;

/// The `facebook/sam3` checkpoint files [`crate::Sam3::load`] needs.
///
/// `model.safetensors` is pinned to the official checkpoint (Hugging Face LFS SHA-256). The two
/// tokenizer files are small text files without a pinned hash: they are only parsed by the
/// tokenizer (never executed) and capped in size. They would be pinned too (size + SHA-256) the day
/// Local Photo's releases held the model.
pub const SAM3_FILES: &[FileSpec] = &[
    FileSpec { name: "vocab.json", size: None, sha256: None, max: 16 << 20 },
    FileSpec { name: "merges.txt", size: None, sha256: None, max: 16 << 20 },
    FileSpec {
        name: crate::WEIGHTS_FILE,
        size: Some(SAM3_WEIGHTS_SIZE),
        sha256: Some("6d06f0a5f84e435071fe6603e61d0b4cc7b40e0d39d487cfd4d67d8cc11cc14a"),
        max: SAM3_WEIGHTS_SIZE,
    },
];

/// Size of the official `model.safetensors` (3.44 GB).
pub const SAM3_WEIGHTS_SIZE: u64 = 3_439_938_512;

/// Where Local Photo downloads the model from by itself, in order: each is a base URL, and file
/// `f` is at `<base>/<f>`. **Empty**: nothing is built in, so the in-app download needs the user's
/// own list (`LOCALPHOTO_SAM3_MIRRORS` or the mirrors file, see [`mirrors`] and docs/ai-masks.md).
///
/// The only location that may ever be listed here is an asset of Local Photo's own releases
/// (`localphoto_fetch::assets`), never a third party's server. The model is not mirrored there:
/// the SAM License allows passing the weights on, but only under its own terms and with duties the
/// distributor takes on, the checkpoint (3.4 GB) is larger than one release asset may be, and
/// Hugging Face's `facebook/sam3` is gated (each user accepts the licence there and downloads with
/// their own token). docs/downloads.md has the detail.
pub const DEFAULT_MIRRORS: &[&str] = &[];

/// Environment variable with extra mirrors (base URLs separated by commas, spaces or newlines),
/// tried before the defaults.
pub const MIRRORS_ENV: &str = "LOCALPHOTO_SAM3_MIRRORS";

/// The mirrors to try for SAM 3, in order: the environment variable's, then the mirrors file's
/// (one base URL per line, `#` comments), then [`DEFAULT_MIRRORS`].
pub fn mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    localphoto_fetch::mirrors(env, file, DEFAULT_MIRRORS)
}

/// Download settings for SAM 3: the defaults, plus [`TOKEN_ENV`] for a gated mirror.
pub fn options() -> Options {
    Options { token_env: Some(TOKEN_ENV), ..Options::default() }
}

/// Environment variable with a bearer token for the SAM 3 mirror's own host (a gated Hugging Face repository).
pub const TOKEN_ENV: &str = "LOCALPHOTO_SAM3_TOKEN";

/// What to tell the user when there is no mirror for the SAM 3 model.
pub fn no_mirrors_message() -> String {
    format!(
        "no download location is configured for the SAM 3 model in this build (set {MIRRORS_ENV}, or put the files in the model folder yourself; see docs/ai-masks.md)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sam3_mirrors_come_from_the_environment_the_file_and_the_defaults() {
        let m = mirrors(Some("https://a.example/x/"), Some(Path::new("/nonexistent/mirrors.txt")));
        assert_eq!(m.len(), 1 + DEFAULT_MIRRORS.len());
        assert!(no_mirrors_message().contains(MIRRORS_ENV));
        // nothing is built in but Local Photo's own release assets (today: nothing at all)
        assert!(DEFAULT_MIRRORS.iter().all(|m| localphoto_fetch::assets::is_ours(&format!("{m}/model.safetensors"))));
    }
}
