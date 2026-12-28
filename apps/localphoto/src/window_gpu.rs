//! The window's renderer and its fallback chain (crash report: on some Windows machines FXC fails
//! to compile egui's own shaders on DX12 — "The parameter is incorrect. (0x80070057)" in
//! `egui_pipeline` — and wgpu's default error handler panicked, killing the app at start-up).
//!
//! - **Windows:** each renderer of [`backend::window_renderer_order`] (DX12, Vulkan, GL, then
//!   eframe's glow) is *probed* before the window opens: a device is created with an error handler
//!   that logs instead of panicking, and egui's pipeline is built inside error scopes. The first
//!   that builds cleanly is handed to eframe as an existing device (so its error handler stays).
//! - **Everywhere:** each start has a marker file, locked while its process lives, that names the renderer
//!   being started and is removed once the window's renderer is up. Left behind by a process that is gone —
//!   the start died or panicked — the next launch tries that renderer last; [`relaunch_after_failure`]
//!   starts that next launch right away.
//! - The renderer that worked is remembered (`<config>/window-renderer`) and tried first next time, but not when
//!   it only stood in for one that failed once: a start also ends because the computer went down or somebody
//!   stopped it. The one that failed gets another chance at the next start, and its second failure in a row
//!   (`<config>/window-failures`) settles it; the failure of another that stood in for it is not its second.
//!   `LOCALPHOTO_GPU_BACKEND=dx12|vulkan|gl|glow` (or `WGPU_BACKEND`) forces one, which is remembered when it opens
//!   the window, whatever failed before.
//! - A start that never got to a renderer (no display to open a window on) says nothing about any: [`after_failure`].
//! - What each step came to is in `graphics.log` ([`crate::graphics_log`]).
//!
//! The suite's own start (`craft_platform::graphics::Launch`) is not used: `AGENTS.md` says why.

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupExisting};
use eframe::wgpu;
use localphoto_engine::gpu::backend::{self, Backends, WindowRenderer};
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Seek as _, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::control_server::Handle;
use crate::graphics_log::GraphicsLog;
use crate::startup_failure::Cause;

/// The variable that chooses the window's renderer; wgpu's own `WGPU_BACKEND` stands in for it.
pub const BACKEND_VAR: &str = "LOCALPHOTO_GPU_BACKEND";

/// Environment variable counting automatic relaunches after a failed start (bounds the chain). It is for that one
/// start: `main` takes it out of the environment, or the app an update starts again would have it too.
pub const RETRY_VAR: &str = "LOCALPHOTO_WINDOW_RETRY";
/// Never more relaunches than renderers to try.
const MAX_RETRIES: u32 = 4;

/// The marker files of [`Files`]: this, the process and [`MARKER_END`]. (Up to 0.3.8 there was one, without the
/// process.)
const MARKER: &str = "window-init";
const MARKER_END: &str = ".marker";

/// The window's renderer for this start.
pub struct Chosen {
    pub renderer: eframe::Renderer,
    pub wgpu_options: WgpuConfiguration,
    pub which: WindowRenderer,
    /// For the user: the last start failed with another renderer, or one failed now.
    pub notice: Option<String>,
    /// The renderers that failed before this one, with their errors.
    pub problems: Vec<String>,
}

/// Files under the settings folder (`None` dir: write nothing — `--memory`, `LOCALPHOTO_NO_PREFS`).
pub struct Files {
    dir: Option<PathBuf>,
    /// The process its marker is named after.
    process: u32,
    /// The renderers in the order they are tried where none was remembered and none failed.
    chain: Vec<WindowRenderer>,
    /// The one the environment forces.
    forced: Option<WindowRenderer>,
    /// The marker of this start, locked: the system lets go of the lock when the process ends, however it ends, so
    /// another start tells a window that is still opening from one that died (a number alone is given again).
    armed: Mutex<Option<File>>,
    /// This start leaves for last what failed before it ([`Failed::avoid`]): what opens the window may only stand in.
    avoids: AtomicBool,
}

/// What the starts before this one say.
#[derive(Debug, Default, PartialEq)]
pub struct Failed {
    /// The renderer the last start died in.
    pub last: Option<WindowRenderer>,
    /// The renderers to leave for last now.
    pub avoid: Vec<WindowRenderer>,
}

impl Files {
    pub fn new(dir: Option<PathBuf>) -> Self {
        // (away from Windows none is probed, and there are the two of `unprobed`)
        let chain = if cfg!(windows) {
            backend::window_renderer_order(None, None, &[], std::env::consts::OS, wgpu::Instance::enabled_backend_features(), true)
        } else {
            vec![WindowRenderer::Wgpu(backend::window_backends()), WindowRenderer::Glow]
        };
        let forced = backend::forced_window_renderer(std::env::var(BACKEND_VAR).ok().as_deref(), std::env::var("WGPU_BACKEND").ok().as_deref());
        Self { forced, ..Self::of_process(dir, std::process::id(), chain) }
    }
    fn of_process(dir: Option<PathBuf>, process: u32, chain: Vec<WindowRenderer>) -> Self {
        Self { dir, process, chain, forced: None, armed: Mutex::new(None), avoids: AtomicBool::new(false) }
    }
    fn marker(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(format!("{MARKER}-{}{MARKER_END}", self.process)))
    }
    fn remembered(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("window-renderer"))
    }
    /// The renderers that failed since the preferred one last worked, one per line and per failure.
    fn failures(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("window-failures"))
    }
    fn parse(text: &str) -> Vec<WindowRenderer> {
        // (away from Windows wgpu picks among several backends, and the name is of all of them)
        let several = |l: &str| (l.trim() == "wgpu").then(|| WindowRenderer::Wgpu(backend::window_backends()));
        text.lines().filter_map(|l| WindowRenderer::parse(l).or_else(|| several(l))).collect()
    }
    fn read(p: Option<PathBuf>) -> Vec<WindowRenderer> {
        p.and_then(|p| std::fs::read_to_string(p).ok()).map(|text| Self::parse(&text)).unwrap_or_default()
    }
    fn write(p: Option<PathBuf>, renderers: &[WindowRenderer]) {
        let Some(p) = p else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text: String = renderers.iter().map(|r| format!("{}\n", r.name())).collect();
        if let Err(e) = std::fs::write(&p, text) {
            log::warn!("window: could not write {}: {e}", p.display());
        }
    }
    fn held(&self) -> MutexGuard<'_, Option<File>> {
        self.armed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The renderers of the starts that ended before their window came up, whose markers are removed. The marker of
    /// a process that lives is not touched: its window is still opening.
    fn take_markers(&self) -> Vec<WindowRenderer> {
        let mut died = Vec::new();
        // (no folder yet: nothing ever started)
        let entries = self.dir.as_ref().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten();
        for entry in entries {
            if !entry.file_name().to_str().is_some_and(|n| n.starts_with(MARKER) && n.ends_with(MARKER_END)) {
                continue;
            }
            let path = entry.path();
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            // Where files can't be locked nothing tells, and a marker counts, or a driver that ends every start
            // would do it for ever.
            if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
                continue;
            }
            let named = std::io::read_to_string(&file).map(|text| Self::parse(&text)).unwrap_or_default();
            Self::discard(&file, &path);
            died.extend(named.into_iter().filter(|r| !died.contains(r)).collect::<Vec<_>>());
        }
        died
    }

    /// Removes the marker `file`, at `path`. Emptied first: another program (an antivirus) may have it open and not let
    /// it be deleted, and what is left must name nobody, or every start would find the same failure again.
    fn discard(file: &File, path: &std::path::Path) {
        if let Err(e) = file.set_len(0) {
            log::warn!("window: could not empty {}: {e}", path.display());
        }
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("window: could not remove {}: {e}", path.display());
        }
    }

    /// What failed before this start. Right after a failure every renderer that failed is left for last; after a
    /// start that went well the first choice among them is tried again, and only the others are.
    pub fn take_failed(&self) -> Failed {
        let died = self.take_markers();
        let mut failures = Self::read(self.failures());
        let last = died.last().copied();
        let mut avoid = Vec::new();
        let again = if last.is_some() {
            failures.extend(died);
            // (forced by hand, a renderer can fail any number of times: the oldest failures go)
            failures.drain(..failures.len().saturating_sub(16));
            Self::write(self.failures(), &failures);
            self.avoids.store(true, Ordering::Relaxed);
            None
        } else {
            // (forced by hand in a start before, one out of the chain is in nobody's way)
            failures.retain(|r| self.chain.contains(r));
            self.first_choice(&failures)
        };
        for r in &failures {
            if Some(*r) != again && !avoid.contains(r) {
                avoid.push(*r);
            }
        }
        // Where every one failed, the one that failed less comes first, or it would be the same one for ever.
        avoid.sort_by_key(|r| count(&failures, *r));
        Failed { last, avoid }
    }

    /// The one of `failures` that would be tried before the others, had none failed. One out of the chain (forced by
    /// hand in a start before, and perhaps remembered) is not tried any more.
    fn first_choice(&self, failures: &[WindowRenderer]) -> Option<WindowRenderer> {
        let remembered = Self::read(self.remembered());
        remembered.iter().chain(&self.chain).find(|r| self.chain.contains(r) && failures.contains(r)).copied()
    }

    /// `r` failed its probe: when it failed before and has opened no window since, that settles it.
    fn failed_probe(&self, r: WindowRenderer) {
        let mut failures = Self::read(self.failures());
        if failures.contains(&r) {
            failures.push(r);
            Self::write(self.failures(), &failures);
        }
    }

    /// Before the window opens: record what is being started.
    pub fn arm(&self, r: WindowRenderer) {
        let Some(path) = self.marker() else { return };
        let mut held = self.held();
        let written = match held.take() {
            Some(file) => Ok(file),
            None => Self::open_marker(&path),
        }
        .and_then(|mut file| {
            file.set_len(0)?;
            file.rewind()?;
            writeln!(file, "{}", r.name())?;
            Ok(file)
        });
        match written {
            Ok(file) => *held = Some(file),
            Err(e) => log::warn!("window: could not write {}: {e}", path.display()),
        }
    }
    fn open_marker(path: &std::path::Path) -> std::io::Result<File> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        if let Err(e) = file.try_lock() {
            log::warn!("window: could not lock {}: {e}; another start may take this one for a failed one", path.display());
        }
        Ok(file)
    }

    /// This start is over and its window never came up: the next one, which may begin before this process ends, finds
    /// the marker as if it had.
    fn give_up(&self) {
        // Said to the system, and not left to the handle: a program another thread is starting may hold a copy.
        if let Some(Err(e)) = self.held().take().map(|file| file.unlock()) {
            log::warn!("window: could not unlock the marker: {e}");
        }
    }

    /// The window's renderer is up: clear the marker and remember it, unless it stands in for a better choice that
    /// failed only once (or that has opened a window since, in another start, and has no failure left). In a start
    /// that followed no failure, or with the renderer the person forced, it stands in for none, and what failed before
    /// is over.
    pub fn started(&self, r: WindowRenderer) {
        self.clear_marker();
        let mut failures = Self::read(self.failures());
        if self.avoids.load(Ordering::Relaxed) && self.forced != Some(r) {
            let Some(first) = self.first_choice(&failures) else { return };
            if first != r && self.comes_before(first, r) && count(&failures, first) < 2 {
                // Its own failures are over; the others wait for the next start.
                if failures.contains(&r) {
                    failures.retain(|f| *f != r);
                    Self::write(self.failures(), &failures);
                }
                return;
            }
        }
        Self::write(self.remembered(), &[r]);
        if !failures.is_empty()
            && let Some(path) = self.failures()
            && let Err(e) = std::fs::remove_file(&path)
        {
            log::warn!("window: could not remove {}: {e}", path.display());
        }
    }
    /// This start proves nothing against its renderer: no trace of it stays.
    fn clear_marker(&self) {
        // (removed while it is locked: nobody finds it without its process)
        if let (Some(file), Some(path)) = (self.held().take(), self.marker()) {
            Self::discard(&file, &path);
            drop(file);
        }
    }
    /// Whether `a` is tried before `b`, had none failed (one that is not in the chain is after all that are).
    fn comes_before(&self, a: WindowRenderer, b: WindowRenderer) -> bool {
        Self::read(self.remembered()).iter().chain(&self.chain).find(|r| **r == a || **r == b) == Some(&a)
    }
    /// The window never came up: its marker is still there.
    pub fn armed(&self) -> bool {
        self.held().is_some()
    }
}

/// How many of `failures` are `r`'s.
fn count(failures: &[WindowRenderer], r: WindowRenderer) -> usize {
    failures.iter().filter(|f| **f == r).count()
}

/// The renderer for this start: see the module docs.
pub fn choose(files: &Files, record: &GraphicsLog) -> Chosen {
    let forced = files.forced;
    let Failed { last: failed, avoid } = files.take_failed();
    let remembered = Files::read(files.remembered()).first().copied();
    let compiled = wgpu::Instance::enabled_backend_features();
    let os = std::env::consts::OS;
    let order = backend::window_renderer_order(forced, remembered, &avoid, os, compiled, true);
    let mut problems = Vec::new();
    let named = |r: Option<WindowRenderer>| r.map_or("none", WindowRenderer::name);
    let names = order.iter().map(|r| r.name()).collect::<Vec<_>>().join(", ");
    record.line(&format!(
        "Order: {names} (chosen by hand: {}, worked last time: {}, stopped the last start: {})",
        named(forced),
        named(remembered),
        named(failed)
    ));
    let chosen = if cfg!(windows) { pick_probed(&order, &mut problems, files, record) } else { Some((unprobed(forced, remembered, &avoid), None)) };
    let (which, existing) = chosen.unwrap_or((WindowRenderer::Glow, None));
    let notice = user_notice(failed, forced, &problems, which);
    log::info!("window: renderer {} (order {names})", which.name());
    record.line(&format!("Opening the window with {}", which.name()));
    let mut wgpu_options = base_options();
    let renderer = match (which, existing) {
        (WindowRenderer::Glow, _) => eframe::Renderer::Glow,
        (WindowRenderer::Wgpu(_), Some(e)) => {
            wgpu_options.wgpu_setup = WgpuSetup::Existing(e);
            eframe::Renderer::Wgpu
        }
        (WindowRenderer::Wgpu(b), None) => {
            if let WgpuSetup::CreateNew(n) = &mut wgpu_options.wgpu_setup {
                n.instance_descriptor.backends = b;
            }
            eframe::Renderer::Wgpu
        }
    };
    Chosen { renderer, wgpu_options, which, notice, problems }
}

/// The renderer away from Windows, where none is probed: eframe's own wgpu set-up, or glow after a start that failed,
/// and once glow is the one remembered.
fn unprobed(forced: Option<WindowRenderer>, remembered: Option<WindowRenderer>, avoid: &[WindowRenderer]) -> WindowRenderer {
    let glow = WindowRenderer::Glow;
    let wgpu = WindowRenderer::Wgpu(backend::window_backends());
    let place = |r| avoid.iter().position(|a| *a == r);
    let instead = match (place(wgpu), place(glow)) {
        // (what failed is one backend forced by hand in the start before: wgpu may open with the same one)
        (None, None) => remembered == Some(glow) || !avoid.is_empty(),
        (Some(_), None) => true,
        (None, Some(_)) => false,
        // both failed: the one that failed less
        (Some(wgpu), Some(glow)) => glow < wgpu,
    };
    if forced.map_or(instead, |f| f == glow) { glow } else { wgpu }
}

/// The variable that chose the window's renderer, where the choice left nothing else to try: on Windows the
/// others of the chain come after the chosen one.
pub fn only_choice() -> Option<&'static str> {
    if cfg!(windows) {
        return None;
    }
    [BACKEND_VAR, "WGPU_BACKEND"].into_iter().find(|name| std::env::var(name).ok().as_deref().and_then(WindowRenderer::parse).is_some())
}

/// What to tell the user about the window's renderer. A renderer that failed its probe is skipped
/// silently (it is logged, and the one that worked is remembered): the app works, so a pop-up with
/// wgpu's error only alarms (#1624). Shown: the last start died, or the forced renderer failed.
fn user_notice(failed: Option<WindowRenderer>, forced: Option<WindowRenderer>, problems: &[String], which: WindowRenderer) -> Option<String> {
    let mut notice = failed.map(|f| format!("The window could not start with its {} renderer last time.", f.name()));
    if forced.is_some() && !problems.is_empty() {
        notice = Some(format!("{} {}", notice.unwrap_or_default(), problems.join(" ")).trim().to_string());
    }
    notice.map(|n| {
        format!(
            "{n} {app} now draws its window with {}. To choose another, start {app} with {var}=dx12, vulkan, gl or glow \
             (see docs/gpu-pipeline.md → Troubleshooting).",
            which.name(),
            app = "Local Photo",
            var = BACKEND_VAR,
        )
    })
}

/// eframe's defaults with the app's backends and DX12 shader compiler (issues #136, #471).
pub fn base_options() -> WgpuConfiguration {
    let mut c = WgpuConfiguration::default();
    if let WgpuSetup::CreateNew(n) = &mut c.wgpu_setup {
        n.instance_descriptor.backends = backend::window_backends();
        n.instance_descriptor.backend_options = backend::backend_options();
        // no indirect-call validation pipeline: Intel Metal fails to compile it and the window never opens (#250)
        n.instance_descriptor.flags = backend::instance_flags_from_env(n.instance_descriptor.flags);
    }
    c
}

/// The first renderer of `order` that probes cleanly (glow is taken without a probe).
fn pick_probed(
    order: &[WindowRenderer],
    problems: &mut Vec<String>,
    files: &Files,
    record: &GraphicsLog,
) -> Option<(WindowRenderer, Option<WgpuSetupExisting>)> {
    pick(order, problems, files, record, probe)
}

/// [`pick_probed`] with the `probe` given (tests).
fn pick<P>(
    order: &[WindowRenderer],
    problems: &mut Vec<String>,
    files: &Files,
    record: &GraphicsLog,
    probe: impl Fn(Backends, &GraphicsLog) -> Result<P, String>,
) -> Option<(WindowRenderer, Option<P>)> {
    for &r in order {
        // Before the driver is touched: one that ends the process while it is probed is then tried last at the
        // next start, instead of ending every start the same way without a word.
        files.arm(r);
        match r {
            WindowRenderer::Glow => return Some((r, None)),
            WindowRenderer::Wgpu(b) => {
                record.line(&format!("Trying {}", r.name()));
                let tried = std::panic::AssertUnwindSafe(|| probe(b, record));
                match std::panic::catch_unwind(tried).unwrap_or_else(|_| Err("panicked".into())) {
                    Ok(e) => return Some((r, Some(e))),
                    Err(e) => {
                        log::error!("window: the {} renderer failed: {e}", r.name());
                        record.line(&format!("{} failed: {e}", r.name()));
                        problems.push(format!("The {} renderer failed ({e}).", r.name()));
                        files.failed_probe(r);
                    }
                }
            }
        }
    }
    None
}

/// Create a device on `backends` and build egui's pipeline on it; any wgpu error is returned.
fn probe(backends: Backends, record: &GraphicsLog) -> Result<WgpuSetupExisting, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        flags: backend::instance_flags_from_env(wgpu::InstanceFlags::from_build_config().with_env()),
        backend_options: backend::backend_options(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance),
        ..Default::default()
    }))
    .map_err(|e| format!("no adapter: {e}"))?;
    let info = adapter.get_info();
    record.line(&format!("{} ({:?}), driver {} {}", info.name, info.device_type, info.driver, info.driver_info));
    let base = if info.backend == wgpu::Backend::Gl { wgpu::Limits::downlevel_webgl2_defaults() } else { wgpu::Limits::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("egui wgpu device"),
        required_limits: wgpu::Limits { max_texture_dimension_2d: 8192, ..base },
        ..Default::default()
    }))
    .map_err(|e| format!("{}: no device: {e}", info.name))?;
    install_error_handler(&device);
    check_pipeline(&device, |d| {
        drop(eframe::egui_wgpu::Renderer::new(d, wgpu::TextureFormat::Bgra8Unorm, eframe::egui_wgpu::RendererOptions::default()));
    })?;
    Ok(WgpuSetupExisting { instance, adapter, device, queue })
}

/// wgpu's default handler for errors outside an error scope panics ("Handling wgpu errors as
/// fatal by default"); this one logs.
pub fn install_error_handler(device: &wgpu::Device) {
    device.on_uncaptured_error(std::sync::Arc::new(|e| log::error!("window: wgpu error: {e}")));
}

/// Run `build` inside validation, internal and out-of-memory error scopes: the first error is
/// returned instead of reaching the uncaptured-error handler.
pub fn check_pipeline(device: &wgpu::Device, build: impl FnOnce(&wgpu::Device)) -> Result<(), String> {
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    build(device);
    let errors = [pollster::block_on(validation.pop()), pollster::block_on(internal.pop()), pollster::block_on(oom.pop())];
    match errors.into_iter().flatten().next() {
        Some(e) => Err(e.to_string()),
        None => Ok(()),
    }
}

/// How many failed starts this one follows, by the `value` of [`RETRY_VAR`]. With any, the app was started by one whose
/// window failed ([`relaunch_after_failure`]), which may still be ending.
pub fn failed_starts(value: Option<std::ffi::OsString>) -> u32 {
    value.and_then(|v| v.to_str()?.parse().ok()).unwrap_or(0)
}

/// The start failed with `e` before the window's renderer came up. When a renderer may be to blame, `start_again` starts
/// the app with the next one, and there is nothing to tell (`None`) if it does. Else the failure is no renderer's: none
/// is tried after it, and nothing is noted, or the starts over SSH would put a good one back for good.
///
/// `loop_ran`: the system's event loop was there, and began to make the window. Without a display it can't be created, and
/// no renderer was touched. Once it runs, its errors may be a renderer's: a driver that breaks the connection to the
/// display server ends the loop with an exit status, and X11 hands over at the end what a driver did wrong.
/// `Error::Winit` is the window itself, made before wgpu is; glow's, made for the OpenGL configuration, fails with
/// `Error::NoGlutinConfigs`.
pub fn after_failure(files: &Files, e: &eframe::Error, loop_ran: bool, start_again: impl FnOnce() -> bool) -> Option<Cause> {
    let elsewhere = match e {
        eframe::Error::WinitEventLoop(_) => !loop_ran,
        eframe::Error::Winit(_) => true,
        _ => false,
    };
    if elsewhere {
        files.clear_marker();
        return Some(Cause::Other);
    }
    if start_again() { None } else { Some(Cause::Graphics { chosen: only_choice() }) }
}

/// The start failed (error or panic) before the window's renderer came up: start the app again,
/// which then tries the next renderer. `false`: not relaunched (it came up, nothing written to
/// disk, or the retries, of which there were `tries`, are used up). The new app takes over the `control` channel, on
/// the same port.
pub fn relaunch_after_failure(files: &Files, tries: u32, control: &Handle) -> bool {
    if !files.armed() {
        return false;
    }
    if tries >= MAX_RETRIES {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    log::warn!("window: the renderer failed to start; starting again with the next one");
    files.give_up();
    next_start(exe, std::env::args_os().skip(1), tries, control).spawn().map_err(|e| log::error!("window: could not start again: {e}")).is_ok()
}

/// This app started once more with the same arguments, `args`, given the `control` channel, closed here.
fn next_start(exe: PathBuf, args: impl IntoIterator<Item = OsString>, tries: u32, control: &Handle) -> std::process::Command {
    let mut next = std::process::Command::new(exe);
    // `hand_over` passes the token on, whichever way it came: not on a command line, where others read it.
    next.args(crate::control_args::without_token(args)).env(RETRY_VAR, (tries + 1).to_string());
    control.hand_over(&mut next);
    next
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = localphoto_testkit::scratch(&format!("app-window-gpu-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// `main` took the token's variable out of the environment, so the next start has it only if it
    /// is handed on; it also finds the port free.
    #[test]
    fn the_next_start_gets_the_control_channel() {
        let tmp = craft_mcp::control_auth::testing::TestTokenDir::new("next-start").unwrap();
        let tokens = tmp.path().join("tokens");
        let token = OsString::from("a-token-the-user-chose-0123456789");
        let control = crate::control_server::tests::open_channel_in(tokens.clone(), Some(token.clone()));
        assert_eq!(std::fs::read_dir(&tokens).unwrap().count(), 1, "the channel is open");
        let args = [OsString::from("--control-token"), token.clone(), OsString::from("a.jpg")];
        let next = next_start(PathBuf::from("localphoto"), args, 1, &control.handle());
        assert_eq!(next.get_args().collect::<Vec<_>>(), ["a.jpg"], "others read a command line");
        let env = |name: &str| next.get_envs().find(|(k, _)| *k == name).and_then(|(_, v)| v);
        assert_eq!(env("LOCALPHOTO_CONTROL_TOKEN"), Some(token.as_os_str()));
        assert_eq!(env(RETRY_VAR), Some(std::ffi::OsStr::new("2")));
        assert_eq!(std::fs::read_dir(&tokens).unwrap().count(), 0, "the channel is still open");
    }

    const DX: WindowRenderer = WindowRenderer::Wgpu(Backends::DX12);
    const VK: WindowRenderer = WindowRenderer::Wgpu(Backends::VULKAN);

    /// The files as the start of the app in `process` has them.
    fn start(d: &std::path::Path, process: u32) -> Files {
        let chain = backend::window_renderer_order(None, None, &[], "windows", Backends::all(), true);
        Files::of_process(Some(d.to_path_buf()), process, chain)
    }

    /// A start that ends before its window comes up: the system lets go of the lock and the marker stays.
    fn dies(d: &std::path::Path, process: u32, with: WindowRenderer) -> Failed {
        let files = start(d, process);
        let found = files.take_failed();
        files.arm(with);
        files.give_up();
        found
    }

    fn remembered(d: &std::path::Path) -> Vec<WindowRenderer> {
        Files::read(start(d, 0).remembered())
    }

    /// The marker names the renderer being started; left behind, the next start reads it as the
    /// failed one (and removes it); a good start removes it and remembers the renderer.
    #[test]
    fn marker_records_the_failed_renderer() {
        let d = dir("marker");
        assert_eq!(dies(&d, 1, DX), Failed::default());
        let f = start(&d, 2);
        assert_eq!(f.take_failed(), Failed { last: Some(DX), avoid: vec![DX] });
        assert_eq!(f.take_failed(), Failed::default(), "told once");
        let d = dir("marker-good");
        let f = start(&d, 1);
        f.arm(DX);
        f.arm(WindowRenderer::Glow);
        assert!(f.armed());
        f.started(WindowRenderer::Glow);
        assert!(!f.armed() && !f.marker().unwrap().exists());
        assert_eq!(remembered(&d), [WindowRenderer::Glow]);
        // nothing written without a settings folder
        let none = Files::new(None);
        none.arm(DX);
        assert!(!none.armed() && !relaunch_after_failure(&none, 0, &Handle::default()));
        // the one marker of the versions up to 0.3.8
        std::fs::write(d.join("window-init.marker"), "dx12\n").unwrap();
        assert_eq!(start(&d, 2).take_failed().last, Some(DX));
        // what is left of one that could not be deleted
        let left = d.join("window-init-9.marker");
        std::fs::write(&left, "").unwrap();
        assert_eq!(start(&d, 3).take_failed(), Failed { last: None, avoid: vec![] });
        assert!(!left.exists());
    }

    /// Another program (an antivirus, a script) has the marker open and doesn't let it be deleted: it stays, and names
    /// nobody. One start that died is one failure, however many starts find what is left, and one that opened is none.
    #[cfg(windows)]
    #[test]
    fn a_marker_that_cannot_be_deleted_counts_once() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let hold = |files: &Files| {
            let (read, write) = (1, 2);
            OpenOptions::new().read(true).share_mode(read | write).open(files.marker().unwrap()).unwrap()
        };
        let d = dir("held");
        let (first, fifth) = (start(&d, 1), start(&d, 5));
        dies(&d, 1, DX);
        let held = hold(&first);
        let files = start(&d, 2);
        assert_eq!(files.take_failed(), Failed { last: Some(DX), avoid: vec![DX] });
        files.arm(VK);
        files.started(VK);
        assert!(first.marker().unwrap().exists(), "it could be deleted");
        assert_eq!(start(&d, 3).take_failed(), Failed::default(), "counted again");
        assert_eq!(Files::read(first.failures()), [DX]);
        drop(held);
        assert_eq!(start(&d, 4).take_failed(), Failed::default());
        assert!(!first.marker().unwrap().exists(), "nobody has it open now");
        // The same for a window that did open.
        fifth.arm(DX);
        let held = hold(&fifth);
        fifth.started(DX);
        assert!(fifth.marker().unwrap().exists(), "it could be deleted");
        assert_eq!(start(&d, 6).take_failed(), Failed::default(), "it opened");
        drop(held);
    }

    /// Two windows opened one after the other: the first is still opening, and is no failure; nor does the second take
    /// its marker away, which would lose its failure if it did fail.
    #[test]
    fn the_marker_of_a_window_still_opening_is_left_alone() {
        let d = dir("alive");
        let opening = start(&d, 1);
        opening.arm(DX);
        let second = start(&d, 2);
        assert_eq!(second.take_failed(), Failed::default());
        second.arm(DX);
        second.started(DX);
        assert!(opening.marker().unwrap().exists());
        opening.give_up();
        assert_eq!(start(&d, 3).take_failed().last, Some(DX), "it ended without a window");
    }

    /// One failure may be anybody's (the computer went down, the start was stopped): the window opens with the next
    /// renderer, and the start after that tries the same one again. It is put back for good when it fails again.
    #[test]
    fn a_renderer_is_put_back_only_when_it_fails_twice_in_a_row() {
        let d = dir("twice");
        let opens = |process: u32, with: WindowRenderer, avoiding: &[WindowRenderer]| {
            let files = start(&d, process);
            assert_eq!(files.take_failed().avoid, avoiding, "start {process}");
            files.arm(with);
            files.started(with);
        };
        opens(1, DX, &[]);
        dies(&d, 2, DX);
        opens(3, VK, &[DX]);
        assert_eq!(remembered(&d), [DX], "vulkan only stood in for it");
        // It works: the failure is forgotten, and the next one is the first again.
        opens(4, DX, &[]);
        dies(&d, 5, DX);
        opens(6, VK, &[DX]);
        assert_eq!(remembered(&d), [DX]);
        // It fails again: two starts lost, and no more.
        assert_eq!(dies(&d, 7, DX), Failed::default());
        opens(8, VK, &[DX]);
        assert_eq!(remembered(&d), [VK]);
        opens(9, VK, &[]);
        assert_eq!(remembered(&d), [VK]);
    }

    /// The start that leaves DX12 for last is still opening when the next one opens with it: it works, and vulkan only
    /// stood in for it.
    #[test]
    fn a_stand_in_that_opens_after_the_one_it_stood_in_for_is_not_remembered() {
        let d = dir("overlap");
        dies(&d, 1, DX);
        let (second, third) = (start(&d, 2), start(&d, 3));
        assert_eq!(second.take_failed().avoid, [DX]);
        second.arm(VK);
        assert_eq!(third.take_failed(), Failed::default());
        third.arm(DX);
        third.started(DX);
        second.started(VK);
        assert_eq!(remembered(&d), [DX]);
    }

    /// No other renderer passes its probe, so the one left for last opens the window after all: its failure is over.
    #[test]
    fn the_renderer_that_failed_once_and_opens_has_no_failure_left() {
        let d = dir("after-all");
        dies(&d, 1, DX);
        let files = start(&d, 2);
        assert_eq!(files.take_failed().avoid, [DX]);
        files.arm(DX);
        files.started(DX);
        assert_eq!(remembered(&d), [DX]);
        assert!(!files.failures().unwrap().exists());
    }

    /// A renderer forced by hand once died, long ago. That is no first failure of the one the windows open with.
    #[test]
    fn an_old_failure_of_another_renderer_does_not_count() {
        let d = dir("old-failure");
        let opens = |process: u32, with: WindowRenderer| {
            let files = start(&d, process);
            files.take_failed();
            files.arm(with);
            files.started(with);
        };
        opens(1, DX);
        dies(&d, 2, WindowRenderer::Wgpu(Backends::GL));
        opens(3, DX);
        assert!(!start(&d, 0).failures().unwrap().exists(), "nothing better failed: DX12 stands in for none");
        opens(4, DX);
        dies(&d, 5, DX);
        opens(6, VK);
        assert_eq!(remembered(&d), [DX], "one failure: vulkan only stood in for it");
        assert_eq!(start(&d, 7).take_failed(), Failed::default(), "and it is tried again");
    }

    /// A start as [`choose`] makes it, on a computer where a renderer opens the window, fails its probe or ends the
    /// process, as `card` says: the one that opened it, if any did.
    fn starts(d: &std::path::Path, process: u32, card: impl Fn(WindowRenderer) -> Card) -> Result<WindowRenderer, WindowRenderer> {
        let files = start(d, process);
        let avoid = files.take_failed().avoid;
        let last_time = Files::read(files.remembered()).first().copied();
        for r in backend::window_renderer_order(None, last_time, &avoid, "windows", Backends::all(), true) {
            files.arm(r);
            match card(r) {
                Card::Opens => {
                    files.started(r);
                    return Ok(r);
                }
                Card::FailsItsProbe => files.failed_probe(r),
                Card::EndsTheProcess => {
                    files.give_up();
                    return Err(r);
                }
            }
        }
        panic!("nothing was left to try");
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Card {
        Opens,
        FailsItsProbe,
        EndsTheProcess,
    }

    const GL: WindowRenderer = WindowRenderer::Wgpu(Backends::GL);

    /// The start was stopped once, and the driver of vulkan, asked in its place, always ends the process: that is one
    /// failure of each, and DX12 is tried again. It opens, or it fails a second time, and that settles it.
    #[test]
    fn the_failure_of_a_stand_in_is_not_the_second_of_the_first_choice() {
        let vulkan_ends = |r| if r == VK { Card::EndsTheProcess } else { Card::Opens };
        let stopped = |d: &std::path::Path| {
            assert_eq!(starts(d, 1, |_| Card::Opens), Ok(DX));
            dies(d, 2, DX);
            assert_eq!(starts(d, 3, vulkan_ends), Err(VK));
            assert_eq!(starts(d, 4, vulkan_ends), Ok(GL));
            assert_eq!(remembered(d), [DX], "gl only stood in for it");
        };
        let d = dir("stand-in-opens");
        stopped(&d);
        assert_eq!(starts(&d, 5, vulkan_ends), Ok(DX));
        assert_eq!(remembered(&d), [DX]);
        assert!(!start(&d, 0).failures().unwrap().exists(), "what failed before is over");
        // The same, and now DX12 ends the process too.
        let d = dir("stand-in-dies");
        stopped(&d);
        let both_end = |r| if r == DX { Card::EndsTheProcess } else { vulkan_ends(r) };
        assert_eq!(starts(&d, 5, both_end), Err(DX));
        assert_eq!(starts(&d, 6, both_end), Ok(GL));
        assert_eq!(remembered(&d), [GL]);
        assert_eq!(starts(&d, 7, both_end), Ok(GL), "and no other start is lost");
        // Or it does not pass its probe: vulkan, which ended the process, is not asked in its place.
        let d = dir("stand-in-probe");
        stopped(&d);
        let refused = |r| if r == DX { Card::FailsItsProbe } else { vulkan_ends(r) };
        assert_eq!(starts(&d, 5, refused), Ok(GL));
        assert_eq!(remembered(&d), [GL]);
    }

    /// The one that opens has no failure left; the one it stands in for keeps its own.
    #[test]
    fn a_stand_in_that_had_failed_and_opens_leaves_the_failure_of_the_first_choice() {
        let d = dir("stand-in-failed");
        dies(&d, 1, DX);
        dies(&d, 2, VK);
        let files = start(&d, 3);
        assert_eq!(files.take_failed(), Failed { last: Some(VK), avoid: vec![DX, VK] });
        files.arm(VK);
        files.started(VK);
        assert!(remembered(&d).is_empty());
        assert_eq!(Files::read(files.failures()), [DX]);
        // Failures of others, twice or not, are not the first choice's.
        let d = dir("others-twice");
        for (process, r) in [(1, VK), (2, DX), (3, VK)] {
            dies(&d, process, r);
        }
        let files = start(&d, 4);
        files.take_failed();
        files.arm(GL);
        files.started(GL);
        assert!(remembered(&d).is_empty(), "DX12 failed once");
    }

    /// Whatever a card does, it ends few starts, and from then on the window opens. With one that opens windows, one
    /// start that was stopped, whichever it was, changes nothing for good.
    #[test]
    fn no_card_ends_the_starts_for_ever() {
        let ways = [Card::Opens, Card::FailsItsProbe, Card::EndsTheProcess];
        for n in 0..54 {
            let card = [ways[n % 3], ways[n / 3 % 3], ways[n / 9 % 3], if n < 27 { Card::Opens } else { Card::EndsTheProcess }];
            if !card.contains(&Card::Opens) {
                continue;
            }
            let way = |r| card[[DX, VK, GL, WindowRenderer::Glow].iter().position(|o| *o == r).unwrap()];
            // `stopped`: the start that is stopped with the renderer it begins with, if one is.
            for stopped in 0..6 {
                let d = dir(&format!("card-{n}-{stopped}"));
                let ends: Vec<_> = (1..14)
                    .map(|process| {
                        let first = std::cell::Cell::new(process == stopped);
                        starts(&d, process, |r| if first.replace(false) { Card::EndsTheProcess } else { way(r) })
                    })
                    .collect();
                let lost = ends.iter().filter(|e| e.is_err()).count();
                // Two of the first choice and one of each other that crashes; the start that was stopped may cost one
                // more round.
                let crash = card.iter().filter(|c| **c == Card::EndsTheProcess).count();
                let most = if crash == 0 { 0 } else { crash + 1 } + if stopped == 0 { 0 } else { crash + 1 };
                assert!(lost <= most && ends[10..].iter().all(|e| *e == ends[12] && e.is_ok()), "{card:?}, stopped {stopped}: {ends:?}");
                if card[0] == Card::Opens {
                    assert_eq!(ends[12], Ok(DX), "{card:?}, stopped {stopped}: {ends:?}");
                }
            }
        }
    }

    /// Forced by hand right after vulkan ended a start, DX12 fails its probe: its second failure, though vulkan's came
    /// between the two.
    #[test]
    fn a_probe_that_fails_counts_after_the_failure_of_another() {
        let d = dir("between");
        dies(&d, 1, DX);
        dies(&d, 2, VK);
        let files = start(&d, 3);
        files.take_failed();
        files.arm(DX);
        files.failed_probe(DX);
        files.arm(GL);
        files.started(GL);
        assert_eq!(remembered(&d), [GL]);
    }

    /// Over SSH, or in a text console: no start gets to a renderer, however many there are, and the first with a display
    /// begins as if they had not been.
    #[test]
    fn a_start_without_a_display_is_no_failure_of_a_renderer() {
        use winit::error::EventLoopError;
        let d = dir("no-display");
        for process in 1..=5 {
            let files = start(&d, process);
            assert_eq!(files.take_failed(), Failed::default());
            files.arm(DX);
            let e = eframe::Error::WinitEventLoop(EventLoopError::RecreationAttempt);
            assert_eq!(after_failure(&files, &e, false, || panic!("no renderer would help")), Some(Cause::Other));
            files.give_up();
            assert!(!files.marker().unwrap().exists() && !files.failures().unwrap().exists());
        }
        // The loop ran, and ended before there was a window: the renderer's driver may have broken it.
        let broke = eframe::Error::WinitEventLoop(EventLoopError::ExitFailure(1));
        let files = start(&d, 6);
        files.arm(DX);
        assert_eq!(after_failure(&files, &broke, true, || true), None, "started again");
        assert_eq!(after_failure(&files, &broke, true, || false), Some(Cause::Graphics { chosen: only_choice() }));
        let failed = eframe::Error::AppCreation("no adapter".into());
        assert_eq!(after_failure(&files, &failed, false, || true), None);
        files.give_up();
        assert_eq!(start(&d, 7).take_failed().last, Some(DX), "the next start knows");
    }

    /// The starts of [`starts`] away from Windows, where wgpu, with all its backends, always ends the process and glow
    /// opens the window. How each one ended.
    fn starts_unprobed(d: &std::path::Path, processes: std::ops::Range<u32>) -> Vec<Result<WindowRenderer, WindowRenderer>> {
        let (glow, wgpu) = (WindowRenderer::Glow, WindowRenderer::Wgpu(backend::window_backends()));
        let one = |process| {
            let files = Files::of_process(Some(d.to_path_buf()), process, vec![wgpu, glow]);
            let avoid = files.take_failed().avoid;
            let r = unprobed(None, Files::read(files.remembered()).first().copied(), &avoid);
            files.arm(r);
            if r == glow {
                files.started(r);
                return Ok(r);
            }
            files.give_up();
            Err(r)
        };
        processes.map(one).collect()
    }

    /// Vulkan was forced by hand and worked, then died once, and is not forced any more. It is not the first choice of the
    /// starts without it: wgpu is, and its own two failures settle glow.
    #[test]
    fn one_out_of_the_chain_that_is_remembered_is_no_first_choice() {
        let d = dir("remembered-out");
        Files::write(start(&d, 0).remembered(), &[VK]);
        dies(&d, 1, VK);
        let ends = starts_unprobed(&d, 2..9);
        assert_eq!(remembered(&d), [WindowRenderer::Glow], "{ends:?}");
        assert_eq!(ends.iter().filter(|e| e.is_err()).count(), 2, "{ends:?}");
        assert!(ends[4..].iter().all(|e| e.is_ok()), "{ends:?}");
    }

    /// Vulkan, forced by hand, failed before glow did. It takes no place of wgpu's, which would then be tried until the
    /// oldest failures go.
    #[test]
    fn the_failure_of_one_out_of_the_chain_is_not_wgpu_s() {
        let d = dir("failed-out");
        Files::write(start(&d, 0).failures(), &[VK]);
        dies(&d, 1, WindowRenderer::Glow);
        let ends = starts_unprobed(&d, 2..9);
        assert_eq!(remembered(&d), [WindowRenderer::Glow], "{ends:?}");
        assert_eq!(ends.iter().filter(|e| e.is_err()).count(), 2, "{ends:?}");
        assert!(ends[4..].iter().all(|e| e.is_ok()), "{ends:?}");
    }

    /// The way back to a renderer put aside, as the documents tell it: one start with it forced, also right after one
    /// that died.
    #[test]
    fn the_renderer_forced_by_hand_that_opens_is_remembered() {
        let d = dir("forced");
        for failed in [&[VK][..], &[VK, DX], &[DX]] {
            Files::write(start(&d, 0).remembered(), &[VK]);
            for r in failed {
                dies(&d, 1, *r);
            }
            let files = Files { forced: Some(DX), ..start(&d, 2) };
            files.take_failed();
            files.arm(DX);
            files.started(DX);
            assert_eq!(remembered(&d), [DX], "{failed:?}");
            assert!(!files.failures().unwrap().exists(), "{failed:?}");
        }
        // Forced, but another one opened the window: it stands in as in any start.
        dies(&d, 1, DX);
        let files = Files { forced: Some(DX), ..start(&d, 2) };
        files.take_failed();
        files.arm(VK);
        files.started(VK);
        assert_eq!(remembered(&d), [DX]);
    }

    /// Away from Windows there are two: wgpu, with all its backends, and glow. The failure of one backend forced by hand
    /// is of neither, and the starts without it don't change.
    #[test]
    fn a_failure_of_one_out_of_the_chain_changes_no_start_after_it() {
        let d = dir("two");
        let wgpu = WindowRenderer::Wgpu(backend::window_backends());
        let start = |process| Files::of_process(Some(d.clone()), process, vec![wgpu, WindowRenderer::Glow]);
        dies(&d, 1, VK);
        let files = start(2);
        assert_eq!(files.take_failed(), Failed { last: Some(VK), avoid: vec![VK] });
        files.arm(WindowRenderer::Glow);
        files.started(WindowRenderer::Glow);
        assert!(remembered(&d).is_empty(), "glow only stood in for it");
        let files = start(3);
        assert_eq!(files.take_failed(), Failed::default());
        files.arm(wgpu);
        files.started(wgpu);
        assert_eq!(remembered(&d), [wgpu]);
        assert!(!files.failures().unwrap().exists());
    }

    /// A renderer the computer hasn't got fails its probe at every start. That is no failure to settle: the next one was
    /// stopped once, and gets its other chance.
    #[test]
    fn a_probe_that_fails_with_no_failure_before_is_not_noted() {
        let d = dir("no-dx12");
        let absent = |r| if r == DX { Card::FailsItsProbe } else { Card::Opens };
        let stopped = |r| if r == VK { Card::EndsTheProcess } else { absent(r) };
        assert_eq!(starts(&d, 1, stopped), Err(VK));
        assert_eq!(starts(&d, 2, absent), Ok(GL));
        assert!(remembered(&d).is_empty(), "vulkan failed once");
        assert_eq!(starts(&d, 3, absent), Ok(VK));
        assert_eq!(remembered(&d), [VK]);
    }

    /// The first choice is the one that worked last time, wherever it is in the chain.
    #[test]
    fn the_remembered_renderer_is_the_first_choice() {
        let d = dir("remembered");
        let ends = |r| if r == DX { Card::EndsTheProcess } else { Card::Opens };
        Files::write(start(&d, 0).remembered(), &[GL]);
        dies(&d, 1, GL);
        assert_eq!(starts(&d, 2, ends), Err(DX));
        assert_eq!(starts(&d, 3, ends), Ok(VK));
        assert_eq!(remembered(&d), [GL], "vulkan only stood in for it");
        assert_eq!(starts(&d, 4, ends), Ok(GL));
    }

    /// However many times one forced by hand failed, the last failure counts.
    #[test]
    fn the_newest_failure_is_never_the_one_left_out() {
        let d = dir("many");
        for process in 1..=20 {
            dies(&d, process, VK);
        }
        dies(&d, 21, DX);
        assert_eq!(start(&d, 22).take_failed().last, Some(DX));
        assert_eq!(Files::read(start(&d, 0).failures()).last(), Some(&DX));
    }

    /// Tried again, it does not even pass its probe.
    #[test]
    fn a_probe_that_fails_after_a_failed_start_is_the_second_failure() {
        let d = dir("probe-second");
        dies(&d, 1, DX);
        let files = start(&d, 2);
        files.take_failed();
        files.arm(VK);
        files.started(VK);
        let files = start(&d, 3);
        assert_eq!(files.take_failed(), Failed::default());
        let record = GraphicsLog::start(None, false);
        let probe = |b: Backends, _: &GraphicsLog| if b == Backends::DX12 { Err("no device".to_string()) } else { Ok(()) };
        assert_eq!(pick(&[DX, VK], &mut Vec::new(), &files, &record, probe), Some((VK, Some(()))));
        files.started(VK);
        assert_eq!(remembered(&d), [VK]);
        // Right after it died, forced by hand: this start would leave it for last, and vulkan would only stand in.
        let d = dir("probe-forced");
        dies(&d, 1, DX);
        let files = start(&d, 2);
        assert_eq!(files.take_failed().avoid, [DX]);
        assert_eq!(pick(&[DX, VK], &mut Vec::new(), &files, &record, probe), Some((VK, Some(()))));
        files.started(VK);
        assert_eq!(remembered(&d), [VK], "it failed twice");
    }

    /// Away from Windows there are two: wgpu and glow.
    #[test]
    fn glow_stands_in_for_wgpu_where_nothing_is_probed() {
        let (glow, wgpu) = (WindowRenderer::Glow, WindowRenderer::Wgpu(backend::window_backends()));
        assert_eq!(unprobed(None, None, &[]), wgpu);
        assert_eq!(unprobed(None, None, &[wgpu]), glow);
        assert_eq!(unprobed(None, Some(glow), &[]), glow);
        assert_eq!(unprobed(None, Some(glow), &[glow]), wgpu);
        // Both failed: the one that failed less, or it would be the same one for ever.
        assert_eq!(unprobed(None, None, &[wgpu, glow]), wgpu);
        assert_eq!(unprobed(None, None, &[glow, wgpu]), glow);
        // One backend forced by hand in the start before is not the wgpu that failed less or more.
        let one = WindowRenderer::Wgpu(Backends::BROWSER_WEBGPU);
        assert_eq!(unprobed(None, None, &[one]), glow);
        assert_eq!(unprobed(None, None, &[one, glow]), wgpu);
        assert_eq!(unprobed(None, None, &[one, glow, wgpu]), glow);
        assert_eq!(unprobed(None, None, &[one, wgpu, glow]), wgpu);
        assert_eq!(unprobed(Some(glow), None, &[]), glow);
        assert_eq!(unprobed(Some(VK), Some(glow), &[wgpu]), wgpu, "chosen by hand");
        // The name of several backends at once is read back.
        assert_eq!(Files::parse(&format!("{}\n", wgpu.name())), [wgpu]);
        // (on Windows there is one, with a name of its own)
        assert_eq!(Files::parse("wgpu\n"), [wgpu]);
    }

    #[test]
    fn a_start_knows_how_many_failed_before_it() {
        assert_eq!(failed_starts(None), 0);
        assert_eq!(failed_starts(Some("2".into())), 2);
        assert_eq!(failed_starts(Some("many".into())), 0);
    }

    /// A driver that ends the process while it is probed leaves no error behind: the marker of the renderer being
    /// tried is there before its probe, so the next start knows and tries it last.
    #[test]
    fn the_renderer_being_probed_is_marked_before_its_driver_is_touched() {
        let d = dir("probing");
        let files = Files::new(Some(d.clone()));
        let record = GraphicsLog::start(Some(&d), false);
        let order = [DX, VK, WindowRenderer::Glow];
        let mut problems = Vec::new();
        let chosen = pick(&order, &mut problems, &files, &record, |b, _| {
            // (read by the handle that has the lock: no other can on Windows)
            let mut held = files.held();
            let marker = held.as_mut().expect("nothing is marked");
            marker.rewind().unwrap();
            let named = Files::parse(&std::io::read_to_string(marker).unwrap());
            assert_eq!(named, [WindowRenderer::Wgpu(b)], "what the next start would find");
            Err::<(), _>("no adapter".to_string())
        });
        assert_eq!(chosen, Some((WindowRenderer::Glow, None)));
        files.give_up();
        assert_eq!(files.take_failed().last, Some(WindowRenderer::Glow));
        assert_eq!(problems.len(), 2, "{problems:?}");
        let log = std::fs::read_to_string(record.path().unwrap()).unwrap();
        for line in ["Trying dx12", "dx12 failed: no adapter", "Trying vulkan"] {
            assert!(log.lines().any(|l| l == line), "{line:?} missing from {log:?}");
        }
    }

    /// #1624: a renderer skipped by the probe (DX12 → Vulkan) is no pop-up; a died start or a
    /// failed forced renderer still is.
    #[test]
    fn probe_fallback_is_silent() {
        let (dx, vk) = (WindowRenderer::Wgpu(Backends::DX12), WindowRenderer::Wgpu(Backends::VULKAN));
        let problems = vec!["The dx12 renderer failed (Validation Error).".to_string()];
        assert_eq!(user_notice(None, None, &problems, vk), None);
        assert_eq!(user_notice(None, None, &[], vk), None);
        let forced = user_notice(None, Some(dx), &problems, vk).unwrap();
        assert!(forced.starts_with("The dx12 renderer failed") && forced.contains("now draws its window with vulkan"), "{forced}");
        let died = user_notice(Some(dx), None, &problems, vk).unwrap();
        assert!(died.contains("last time") && !died.contains("Validation Error"), "{died}");
    }

    /// The crash report: a pipeline that fails validation must come back as an error, never as
    /// wgpu's default panic. Needs an adapter; skipped where there is none (CI without a GPU).
    #[test]
    fn pipeline_errors_are_captured_not_panics() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend::window_backends(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            localphoto_testkit::skip!(Gpu, "no GPU adapter");
            return;
        };
        let Ok((device, _queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())) else {
            localphoto_testkit::skip!(Gpu, "no GPU device");
            return;
        };
        install_error_handler(&device);
        // a shader that does not validate, then a pipeline using it (like a failed FXC compile)
        let r = check_pipeline(&device, |d| {
            let m = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("broken"),
                source: wgpu::ShaderSource::Wgsl("@vertex fn vs_main() -> @builtin(position) vec4<f32> { return undefined_thing; }".into()),
            });
            let _ = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("egui_pipeline"),
                layout: None,
                vertex: wgpu::VertexState { module: &m, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            });
        });
        assert!(r.is_err(), "{r:?}");
        // egui's own pipeline builds cleanly here
        check_pipeline(&device, |d| {
            drop(eframe::egui_wgpu::Renderer::new(d, wgpu::TextureFormat::Bgra8Unorm, eframe::egui_wgpu::RendererOptions::default()));
        })
        .unwrap();
        // outside a scope: logged by our handler, not a panic
        let _ = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl("not wgsl".into()) });
    }
}
