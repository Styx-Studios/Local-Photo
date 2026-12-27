//! `graphics.log`, next to the log: what one start of the app did to get its window drawn. A driver that takes
//! the process down leaves the last line written, which says what was being tried. It names renderers, graphics
//! cards and drivers, and nothing else.

use std::cell::Cell;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// The file's name inside the log folder.
pub const GRAPHICS_LOG: &str = "graphics.log";

/// The record of this start. Without a path, or once a write fails, it writes nothing: it never stops the app
/// from opening.
#[derive(Debug, Default)]
pub struct GraphicsLog {
    path: Option<PathBuf>,
    lost: Cell<bool>,
}

impl GraphicsLog {
    /// The file in `folder`, started over; or gone on with by an app that `follows` a failed start.
    pub fn start(folder: Option<&Path>, follows: bool) -> Self {
        let record = Self { path: folder.map(|f| f.join(GRAPHICS_LOG)), lost: Cell::new(false) };
        if follows {
            record.line("Started again after a failure");
            return record;
        }
        let version = env!("CARGO_PKG_VERSION");
        record.write(|path| {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(path, format!("Graphics of Local Photo {version} ({} {})\n", std::env::consts::OS, std::env::consts::ARCH))
        });
        record
    }

    /// Adds a line. It is in the file when this returns.
    pub fn line(&self, text: &str) {
        // Opened and closed each time: another window of the app may start the file over meanwhile.
        let text: String = text.chars().take(1000).map(|c| if c == '\n' { ' ' } else { c }).collect();
        self.write(|path| writeln!(OpenOptions::new().append(true).create(true).open(path)?, "{text}"));
    }

    fn write(&self, write: impl FnOnce(&Path) -> io::Result<()>) {
        if let Some(path) = self.path()
            && let Err(why) = write(path)
        {
            log::warn!("graphics: this start has no record: {why}");
            self.lost.set(true);
        }
    }

    /// Where the record is, if it is anywhere.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref().filter(|_| !self.lost.get())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_start_begins_the_file_and_its_next_try_goes_on() {
        let folder = localphoto_testkit::scratch("graphics-log").join("logs");
        let read = || std::fs::read_to_string(folder.join(GRAPHICS_LOG)).unwrap();
        GraphicsLog::start(Some(&folder), false).line("Trying dx12");
        assert!(read().starts_with("Graphics of Local Photo ") && read().ends_with("\nTrying dx12\n"), "{}", read());
        GraphicsLog::start(Some(&folder), true).line("two\nlines");
        assert!(read().ends_with("Trying dx12\nStarted again after a failure\ntwo lines\n"), "{}", read());
        GraphicsLog::start(Some(&folder), false);
        assert_eq!(read().lines().count(), 1, "each opening has its own");
    }

    /// A record that can't be written is given up on, and nothing says that it exists.
    #[test]
    fn a_record_that_fails_is_not_named() {
        let folder = localphoto_testkit::scratch("graphics-log-file");
        std::fs::write(&folder, b"a file where the folder would be").unwrap();
        let record = GraphicsLog::start(Some(&folder), false);
        record.line("Trying dx12");
        assert_eq!(record.path(), None);
        assert_eq!(GraphicsLog::start(None, false).path(), None);
    }
}
