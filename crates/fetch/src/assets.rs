//! Where Local Photo's own downloads live: the assets of releases of its own repository.
//!
//! Every model or data file the app offers to download by itself comes from here and from nowhere
//! else: no third-party server is contacted, and there is no fallback to the place the file was
//! first published. A crate that knows a downloadable file names the release and the file (with
//! its size and SHA-256); the address is put together by [`url`], from [`RELEASES`].
//!
//! What may be mirrored is decided file by file from its licence (see `docs/downloads.md`): a file
//! whose terms do not allow redistribution has no asset, and the user installs it from a file.

/// The one address every built-in download starts with.
pub const RELEASES: &str = "https://github.com/Styx-Studios/Local-Photo/releases/download";

/// The site named to the user before a built-in download starts.
pub const HOST: &str = "github.com";

/// How the reason starts when a server does not have a file (see [`not_published`]).
pub(crate) const NOT_FOUND: &str = "not found (HTTP ";

/// The address of `file` in the release tagged `release`.
pub fn url(release: &str, file: &str) -> String {
    format!("{RELEASES}/{release}/{file}")
}

/// Whether `url` is one of Local Photo's own release assets.
pub fn is_ours(url: &str) -> bool {
    url.strip_prefix(RELEASES).is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a download failed because the file is not there (HTTP 404 or 410 from every address
/// tried): for one of our assets, the release that should hold it has not been published.
pub fn not_published(e: &crate::DownloadError) -> bool {
    matches!(e, crate::DownloadError::AllMirrorsFailed { errors, .. } if !errors.is_empty() && errors.iter().all(|e| e.contains(NOT_FOUND)))
}

/// What to tell the user when [`not_published`] holds for `what` ("the model", "the place names").
pub fn not_published_message(what: &str) -> String {
    format!(
        "Local Photo's download of {what} is not published yet ({HOST} does not have the file). Nothing was downloaded from anywhere else: get the file from its own page and install it from the file, or try again after updating Local Photo"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DownloadError;

    #[test]
    fn every_asset_address_is_under_the_one_constant() {
        assert_eq!(url("assets-1", "model.onnx"), "https://github.com/Styx-Studios/Local-Photo/releases/download/assets-1/model.onnx");
        assert!(is_ours(&url("assets-1", "a.zip")));
        assert!(RELEASES.starts_with("https://") && RELEASES.contains(HOST) && !RELEASES.ends_with('/'));
        for other in [
            "https://huggingface.co/fal/AuraFace-v1/resolve/main/glintr100.onnx",
            "https://download.geonames.org/export/dump/cities15000.zip",
            "https://github.com/Styx-Studios/Local-Photo/releases/downloads/x",
            "https://github.com/Styx-Studios/Local-Photo/releases/download",
            "http://github.com/Styx-Studios/Local-Photo/releases/download/assets-1/a",
            "",
        ] {
            assert!(!is_ours(other), "{other}");
        }
    }

    #[test]
    fn a_file_missing_everywhere_is_not_published_and_other_failures_are_not() {
        let missing = |errors: &[&str]| DownloadError::AllMirrorsFailed { file: "f".into(), errors: errors.iter().map(|e| e.to_string()).collect() };
        assert!(not_published(&missing(&["github.com: not found (HTTP 404)"])));
        assert!(not_published(&missing(&["a: not found (HTTP 404)", "b: not found (HTTP 410)"])));
        assert!(!not_published(&missing(&["a: not found (HTTP 404)", "b: connection refused"])));
        assert!(!not_published(&missing(&["a: the file is damaged or not the official one (SHA-256 00)"])));
        assert!(!not_published(&missing(&[])));
        assert!(!not_published(&DownloadError::NoMirrors));
        assert!(!not_published(&DownloadError::Cancelled));
        let m = not_published_message("the model");
        assert!(m.contains("not published yet") && m.contains("the model") && m.contains("anywhere else"), "{m}");
    }
}
