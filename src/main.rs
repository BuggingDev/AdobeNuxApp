//! NuxApps: installs, updates and starts Premiere Pro and After Effects on Linux.

mod app;
mod backend;
mod clipboard;
mod icons;
mod nuxlink;
mod system;
mod theme;
mod view;

use std::error::Error;
use std::path::{Path, PathBuf};

use iron_engine_ui::core::conductor::CloseDecision;
use iron_engine_ui::prelude::*;
use winit::platform::wayland::WindowAttributesExtWayland;

/// The names Vulkan drivers of this machine are described by, without the
/// software one when a real card exists. Loading it brings LLVM: 100 MB for
/// a driver nobody uses.
fn vulkan_drivers() -> Option<String> {
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d", "/usr/local/share/vulkan/icd.d"] {
        found.extend(std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json")));
    }
    let software = |p: &PathBuf| p.file_name().is_some_and(|n| {
        let name = n.to_string_lossy();
        name.starts_with("lvp_") || name.contains("swrast")
    });
    let cards: Vec<String> = found.iter().filter(|p| !software(p) && has_card(p)).map(|p| p.display().to_string()).collect();
    (!cards.is_empty() && cards.len() < found.len()).then(|| cards.join(":"))
}

/// Mesa installs drivers for every card; keep those whose card is here.
fn has_card(driver: &Path) -> bool {
    let name = driver.file_name().unwrap_or_default().to_string_lossy();
    let vendors: &[&str] = if name.starts_with("nvidia") || name.starts_with("nouveau") { &["0x10de"] }
        else if name.starts_with("radeon") || name.starts_with("amd") { &["0x1002"] }
        else if name.starts_with("intel") { &["0x8086"] } else { return true };
    std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().any(|card| {
        std::fs::read_to_string(card.path().join("device/vendor")).is_ok_and(|v| vendors.contains(&v.trim()))
    })
}

/// The C allocator's settings (glibc).
mod memory {
    use std::ffi::c_int;
    unsafe extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
        fn malloc_trim(pad: usize) -> c_int;
    }
    const M_MMAP_THRESHOLD: c_int = -3;
    const M_ARENA_MAX: c_int = -8;

    /// One heap for all threads, and large blocks on their own, so freed memory can go back.
    pub fn small() {
        // SAFETY: plain settings, made before the first thread starts.
        unsafe { mallopt(M_ARENA_MAX, 1); mallopt(M_MMAP_THRESHOLD, 64 << 10); }
    }

    /// Gives freed pages back to the system: starting takes far more memory than running.
    pub fn give_back() {
        // SAFETY: malloc_trim only returns free pages and takes its own lock.
        unsafe { malloc_trim(0); }
    }
}

/// This winit version delivers file drops on X11 only. Keep native Wayland
/// when there is no usable local XWayland server or a dedicated socket was passed.
fn use_xwayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
        && std::env::var_os("WAYLAND_SOCKET").is_none_or(|s| s.is_empty())
        && std::env::var("DISPLAY").is_ok_and(|s| s.starts_with(':'))
        && x11rb::connect(None).is_ok()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == system::COLORS_FLAG) {
        std::process::exit(system::print_picture_colors(Path::new(args.get(2).map_or("".as_ref(), |a| a.as_os_str()))));
    }
    match args.get(1).and_then(|a| a.to_str()) {
        Some("--version") => { println!("NuxApps {} {}", env!("CARGO_PKG_VERSION"), backend::BUILT_FROM.unwrap_or("without a commit")); return Ok(()) }
        Some("--install") => { backend::install_self()?; println!("NuxApps is installed. Open it from your applications menu."); return Ok(()) }
        Some("--remove") => { backend::remove_self()?; println!("NuxApps is removed. The editors and ~/.config/nuxapps are still there."); return Ok(()) }
        _ => {}
    }
    // Someone who downloads the program and opens it gets it installed by that.
    if backend::RELEASE && !backend::runs_installed() && backend::install_self().is_ok() {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(backend::own_program()).args(&args[1..]).exec();
        eprintln!("NuxApps is installed but did not start: {error}");
    }
    memory::small();
    // One graphics API and only this card's driver: half the memory of the defaults.
    let drivers = vulkan_drivers();
    let mut env = vec![("WGPU_BACKEND", "vulkan"), ("VK_LOADER_LAYERS_DISABLE", "~implicit~")];
    if let Some(drivers) = &drivers { env.push(("VK_DRIVER_FILES", drivers)) }
    let xwayland = use_xwayland();
    backend::set_own_env(&env, if xwayland { &["WAYLAND_DISPLAY"] } else { &[] });

    let desktop = std::thread::spawn(|| {
        let desktop = system::desktop();
        let colors = desktop.wallpaper.as_deref().map(system::picture_colors).unwrap_or_default();
        (desktop, colors)
    });
    let page = args.get(1).and_then(|a| a.to_str()?.strip_prefix("--page=")).and_then(|name| {
        app::Page::ALL.into_iter().find(|p| format!("{p:?}").eq_ignore_ascii_case(name))
    }).unwrap_or(app::Page::Home);

    let mut window = WinitApp::new("NuxApps", 1080, 740).with_single_instance("nuxapps")?;
    if window.hand_off_to_running_instance() { return Ok(()) }
    // Native Wayland has wl-clipboard, which the interface library uses.
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|s| s.is_empty()) { clipboard::install() }
    let ui = app::start(window.main_handle(), page);
    if xwayland { app::log("[INFO] Using XWayland for file drops.") }
    if let Ok((desktop, colors)) = desktop.join() {
        theme::set_desktop(desktop.dark, desktop.accent);
        ui.wallpaper.set(colors);
    }
    let (theme, metrics) = theme::first(&ui.look.get(), ui.app.get(), &ui.wallpaper.get());
    app::begin();
    window = window
        .with_theme(theme)
        .with_ui_metrics(metrics)
        .with_custom_title_bar(true)
        .with_window_attributes(Box::new(|window| WindowAttributesExtWayland::with_name(window, "nuxapps", "nuxapps")))
        .with_system_preferences(true, false)
        .with_min_size(720, 600)
        .with_gpu_released_when_hidden(true)
        .with_on_idle(std::time::Duration::from_secs(2), |_| memory::give_back())
        .with_on_close_requested(|_| if app::may_close() { CloseDecision::Close } else { CloseDecision::Cancel })
        .with_on_file_drop(|_, batch| app::files_dropped(batch.paths()))
        .with_root(view::root());
    window.run()?;
    Ok(())
}
