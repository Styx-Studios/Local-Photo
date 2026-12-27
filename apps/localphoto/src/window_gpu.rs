//! The window's renderer and its fallback chain (crash report: on some Windows machines FXC fails
//! to compile egui's own shaders on DX12 — "The parameter is incorrect. (0x80070057)" in
//! `egui_pipeline` — and wgpu's default error handler panicked, killing the app at start-up).
//!
//! - **Windows:** each renderer of [`backend::window_renderer_order`] (DX12, Vulkan, GL, then
//!   eframe's glow) is *probed* before the window opens: a device is created with an error handler
//!   that logs instead of panicking, and egui's pipeline is built inside error scopes. The first
//!   that builds cleanly is handed to eframe as an existing device (so its error handler stays).
//! - **Everywhere:** a marker file names the renderer being started and is removed once the
//!   window's renderer is up. Left behind — the start died or panicked — the next launch tries that
//!   renderer last; [`relaunch_after_failure`] starts that next launch right away.
//! - The renderer that worked is remembered (`<config>/window-renderer`, Windows only) and tried
//!   first next time. `LOCALPHOTO_GPU_BACKEND=dx12|vulkan|gl|glow` (or `WGPU_BACKEND`) forces one.
//! - What each step came to is in `graphics.log` ([`crate::graphics_log`]).
//!
//! The suite's own start (`craft_platform::graphics::Launch`) is not used: `AGENTS.md` says why.

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupExisting};
use eframe::wgpu;
use localphoto_engine::gpu::backend::{self, Backends, WindowRenderer};
use std::path::PathBuf;

use crate::control_server::Handle;
use crate::graphics_log::GraphicsLog;

/// The variable that chooses the window's renderer; wgpu's own `WGPU_BACKEND` stands in for it.
pub const BACKEND_VAR: &str = "LOCALPHOTO_GPU_BACKEND";

/// Environment variable counting automatic relaunches after a failed start (bounds the chain).
const RETRY_VAR: &str = "LOCALPHOTO_WINDOW_RETRY";
/// Never more relaunches than renderers to try.
const MAX_RETRIES: u32 = 4;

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
}

impl Files {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir }
    }
    fn marker(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("window-init.marker"))
    }
    fn remembered(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("window-renderer"))
    }
    fn read(p: Option<PathBuf>) -> Option<WindowRenderer> {
        std::fs::read_to_string(p?).ok().as_deref().and_then(WindowRenderer::parse)
    }
    fn write(p: Option<PathBuf>, r: WindowRenderer) {
        let Some(p) = p else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(&p, format!("{}\n", r.name())) {
            log::warn!("window: could not write {}: {e}", p.display());
        }
    }
    /// The renderer the last start died in (marker left behind), removing the marker.
    pub fn take_failed(&self) -> Option<WindowRenderer> {
        let m = self.marker()?;
        let r = Self::read(Some(m.clone()));
        let _ = std::fs::remove_file(m);
        r
    }
    /// Before the window opens: record what is being started.
    pub fn arm(&self, r: WindowRenderer) {
        Self::write(self.marker(), r);
    }
    /// The window's renderer is up: clear the marker and (Windows) remember it.
    pub fn started(&self, r: WindowRenderer) {
        if let Some(m) = self.marker() {
            let _ = std::fs::remove_file(m);
        }
        if cfg!(windows) {
            Self::write(self.remembered(), r);
        }
    }
    /// The marker is still there: the window never came up.
    pub fn armed(&self) -> bool {
        self.marker().is_some_and(|m| m.exists())
    }
}

/// The renderer for this start: see the module docs.
pub fn choose(files: &Files, record: &GraphicsLog) -> Chosen {
    let forced = backend::forced_window_renderer(std::env::var(BACKEND_VAR).ok().as_deref(), std::env::var("WGPU_BACKEND").ok().as_deref());
    let failed = files.take_failed();
    let remembered = if cfg!(windows) { Files::read(files.remembered()) } else { None };
    let compiled = wgpu::Instance::enabled_backend_features();
    let os = std::env::consts::OS;
    let order = backend::window_renderer_order(forced, remembered, failed, os, compiled, true);
    let mut problems = Vec::new();
    let named = |r: Option<WindowRenderer>| r.map_or("none", WindowRenderer::name);
    let names = order.iter().map(|r| r.name()).collect::<Vec<_>>().join(", ");
    record.line(&format!(
        "Order: {names} (chosen by hand: {}, worked last time: {}, stopped the last start: {})",
        named(forced),
        named(remembered),
        named(failed)
    ));
    let chosen = if cfg!(windows) {
        pick_probed(&order, &mut problems, files, record)
    } else if forced == Some(WindowRenderer::Glow) || (forced.is_none() && failed.is_some_and(|f| f != WindowRenderer::Glow)) {
        // elsewhere eframe's own wgpu set-up stays the default; glow after a failed start
        Some((WindowRenderer::Glow, None))
    } else {
        Some((WindowRenderer::Wgpu(backend::window_backends()), None))
    };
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

/// How many failed starts this one follows ([`relaunch_after_failure`]).
fn tries() -> u32 {
    std::env::var(RETRY_VAR).ok().and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// This app was started by one whose window failed, which may still be ending.
pub fn relaunched() -> bool {
    tries() > 0
}

/// The start failed (error or panic) before the window's renderer came up: start the app again,
/// which then tries the next renderer. `false`: not relaunched (it came up, nothing written to
/// disk, or the retries are used up). The new app takes over the `control` channel, on the same port.
pub fn relaunch_after_failure(files: &Files, control: &Handle) -> bool {
    if !files.armed() {
        return false;
    }
    let tries = tries();
    if tries >= MAX_RETRIES {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    log::warn!("window: the renderer failed to start; starting again with the next one");
    next_start(exe, tries, control).spawn().map_err(|e| log::error!("window: could not start again: {e}")).is_ok()
}

/// This app started once more with the same arguments, given the `control` channel, closed here.
fn next_start(exe: PathBuf, tries: u32, control: &Handle) -> std::process::Command {
    let mut next = std::process::Command::new(exe);
    // `hand_over` passes the token on, whichever way it came: not on a command line, where others read it.
    next.args(crate::control_args::without_token(std::env::args_os().skip(1))).env(RETRY_VAR, (tries + 1).to_string());
    control.hand_over(&mut next);
    next
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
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
        let token = std::ffi::OsString::from("a-token-the-user-chose-0123456789");
        let control = crate::control_server::tests::open_channel_in(tokens.clone(), Some(token.clone()));
        assert_eq!(std::fs::read_dir(&tokens).unwrap().count(), 1, "the channel is open");
        let next = next_start(PathBuf::from("localphoto"), 1, &control.handle());
        let env = |name: &str| next.get_envs().find(|(k, _)| *k == name).and_then(|(_, v)| v);
        assert_eq!(env("LOCALPHOTO_CONTROL_TOKEN"), Some(token.as_os_str()));
        assert_eq!(env(RETRY_VAR), Some(std::ffi::OsStr::new("2")));
        assert_eq!(std::fs::read_dir(&tokens).unwrap().count(), 0, "the channel is still open");
    }

    /// The marker names the renderer being started; left behind, the next start reads it as the
    /// failed one (and removes it); a good start removes it and remembers the renderer (Windows).
    #[test]
    fn marker_records_the_failed_renderer() {
        let d = dir("marker");
        let f = Files::new(Some(d.clone()));
        let dx = WindowRenderer::Wgpu(Backends::DX12);
        f.arm(dx);
        assert!(f.armed());
        assert_eq!(f.take_failed(), Some(dx));
        assert!(!f.armed());
        assert_eq!(f.take_failed(), None);
        f.arm(WindowRenderer::Glow);
        f.started(WindowRenderer::Glow);
        assert!(!f.armed());
        assert_eq!(Files::read(f.remembered()), cfg!(windows).then_some(WindowRenderer::Glow));
        // nothing written without a settings folder
        let none = Files::new(None);
        none.arm(dx);
        assert!(!none.armed() && !relaunch_after_failure(&none, &Handle::default()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A driver that ends the process while it is probed leaves no error behind: the marker of the renderer being
    /// tried is there before its probe, so the next start knows and tries it last.
    #[test]
    fn the_renderer_being_probed_is_marked_before_its_driver_is_touched() {
        let d = dir("probing");
        let files = Files::new(Some(d.clone()));
        let record = GraphicsLog::start(Some(&d), false);
        let order = [WindowRenderer::Wgpu(Backends::DX12), WindowRenderer::Wgpu(Backends::VULKAN), WindowRenderer::Glow];
        let mut problems = Vec::new();
        let chosen = pick(&order, &mut problems, &files, &record, |b, _| {
            assert_eq!(Files::read(files.marker()), Some(WindowRenderer::Wgpu(b)), "what the next start would find");
            Err::<(), _>("no adapter".to_string())
        });
        assert_eq!(chosen, Some((WindowRenderer::Glow, None)));
        assert_eq!(files.take_failed(), Some(WindowRenderer::Glow));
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
