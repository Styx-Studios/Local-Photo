//! What a close would lose, and what is written when there is no time to ask.
//!
//! An update closes the app through the normal path, which asks about tasks and about changes the disk
//! refused, so it waits while something would be cut short or lost ([`LocalPhotoApp::holds_open_work`]). The end
//! of the Windows session asks nothing at all: what is only in memory then is written
//! ([`LocalPhotoApp::save_for_session_end`]). What each of them loses all the same is in `AGENTS.md`.

use std::fmt::Write as _;
use std::time::Duration;

use web_time::Instant;

use crate::LocalPhotoApp;

/// How long background work that reports nothing new still holds an update. It should end by itself; a
/// network folder that never answers must not hold every update from then on.
const STUCK: Duration = Duration::from_secs(10 * 60);

/// Background work whose end nobody waits for: it goes on at the next start from where it was.
const RESUMES: [&str; 2] = ["faces", "facesGpu"];

/// How long after its beginning one phase of the end of the session still begins to write an XMP sidecar, which come
/// last. There are two phases, and the system gives about five seconds for everything.
const SESSION_END_WAIT: Duration = Duration::from_millis(1500);

/// This module's state in the app.
#[derive(Default)]
pub(crate) struct Closing {
    progress: Progress,
    /// The window's context: neither a close nor the end of the session brings one.
    ctx: Option<egui::Context>,
}

/// The background work as it was last seen, and since when it has said the same.
#[derive(Default)]
struct Progress(Option<(String, Instant)>);

impl Progress {
    /// Takes what the work says at `now` → whether it is still worth waiting for.
    fn moving(&mut self, says: String, now: Instant) -> bool {
        if says.is_empty() {
            self.0 = None;
            return false;
        }
        match &self.0 {
            Some((last, since)) if *last == says => now.saturating_duration_since(*since) < STUCK,
            _ => {
                self.0 = Some((says, now));
                true
            }
        }
    }
}

impl LocalPhotoApp {
    /// Once per frame: the context whose fields a close has to look in.
    pub(crate) fn note_context(&mut self, ctx: &egui::Context) {
        if self.closing.ctx.is_none() {
            self.closing.ctx = Some(ctx.clone());
        }
    }

    /// Whether closing the app now would lose something the person started. Each line ends by itself in a
    /// bounded time or is on the screen for the person to end: what can stay for good out of sight is not
    /// here, or an update would never install and nobody would know why.
    pub(crate) fn holds_open_work(&mut self, ctx: &egui::Context, now: Instant) -> bool {
        let says = self.background_work();
        let working = self.closing.progress.moving(says, now);
        // A drag, a slider or a brush stroke; text in a field, which the click on the card takes the keyboard from.
        let hands = ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused();
        // The status bar keeps saying that the disk refuses them.
        let unsaved = self.session.unsaved().is_some();
        working || hands || unsaved || self.is_asking() || self.ui.slideshow.is_some() || self.controlled()
    }

    /// Whether a dialog of the app or of the system, or a notice, waits for its answer.
    pub(crate) fn is_asking(&self) -> bool {
        self.ui.dialog.is_some()
            || self.palette.is_open()
            || !self.pending_picks.is_empty()
            || crate::panels::notices::blocks_input(self)
            || crate::panels::library_problem::blocks_dialog_input(self)
    }

    /// Is a request of the control channel still being carried out: input it has yet to inject, or a capture of
    /// the window it waits for?
    fn controlled(&self) -> bool {
        !self.synthetic.is_empty() || !self.pending_screenshots.is_empty() || !self.pending_gestures.is_empty()
    }

    /// What the work off the UI thread says of itself; empty when there is none.
    fn background_work(&self) -> String {
        let mut says = String::new();
        // Writing to a `String` can't fail.
        for task in self.session.activity.list().iter().filter(|t| !RESUMES.contains(&t.kind)) {
            let _ = write!(says, "{} {}/{} {};", task.id, task.done, task.total, task.detail);
        }
        // Tried again every few seconds; a folder that stays offline doesn't hold the update for good.
        let sidecars = self.session.unsaved_sidecars();
        if sidecars > 0 {
            let _ = write!(says, "sidecars {sidecars};");
        }
        // Whoever drives the app may have gone without ending the adjustment, which closing then does.
        if let Some(adjustment) = &self.session.interaction {
            let _ = write!(says, "{} {};", adjustment.label, self.session.catalog.revision);
        }
        says
    }

    /// Saves the text of the fields that save when they are left, for a close that comes before that: to the
    /// photos each edit began on. The fields stay as they are.
    pub(crate) fn save_open_fields(&mut self) {
        let Some(ctx) = self.closing.ctx.clone() else { return };
        crate::panels::right::save_open_fields(self, &ctx);
        crate::panels::masking::save_open_names(self);
        crate::panels::settings::save_open_fields(self, &ctx);
    }

    /// Forgets the text of those fields, and of a face's name, and takes the keyboard off them: the items they are for
    /// are gone.
    pub(crate) fn forget_open_fields(&mut self) {
        self.ui.renaming_mask = None;
        self.ui.name_edit = None;
        let Some(ctx) = &self.closing.ctx else { return };
        crate::panels::right::forget_open_fields(ctx);
        crate::panels::settings::forget_open_fields(ctx);
        ctx.memory_mut(egui::Memory::stop_text_input);
    }

    /// The session ends and nobody will answer a question: the text of an open field, the adjustment being
    /// dragged and the view go to the library, `save_preferences` writes the preferences, and the XMP sidecars
    /// that wait come last. Runs inside the system's message: no dialog, no thread to wait for. The library comes
    /// first because it is what can't be made again; a sidecar can, and its folder may be the one that doesn't
    /// answer. Harmless when repeated: what didn't change is not written again.
    pub fn save_for_session_end(&mut self, save_preferences: impl FnOnce(&mut Self)) {
        self.save_for_session_end_within(SESSION_END_WAIT, save_preferences);
    }

    fn save_for_session_end_within(&mut self, wait: Duration, save_preferences: impl FnOnce(&mut Self)) {
        use localphoto_engine::guard;
        let started = Instant::now();
        self.session.defer_sidecars = true;
        // A panic in one part (a bug, logged by the guard) doesn't keep the others from being written.
        if let Err(e) = guard::catch("the open fields at the end of the session", || self.save_open_fields()) {
            log::error!("the session ends: {e}");
        }
        match guard::catch("the library at the end of the session", || self.session.save_for_session_end()) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log::error!("the session ends with changes not saved: {e}"),
            Err(e) => log::error!("the session ends: {e}"),
        }
        if let Err(e) = guard::catch("the preferences at the end of the session", || save_preferences(self)) {
            log::error!("the session ends: {e}");
        }
        self.session.defer_sidecars = false;
        let deadline = started + wait;
        if let Err(e) = guard::catch("the sidecars at the end of the session", || self.session.retry_unsaved_sidecars_until(deadline)) {
            log::error!("the session ends: {e}");
        }
        let waiting = self.session.unsaved_sidecars();
        if waiting > 0 {
            log::warn!("the session ends with {waiting} XMP sidecars to write");
        }
    }
}

#[cfg(test)]
#[path = "closing_tests.rs"]
mod tests;
