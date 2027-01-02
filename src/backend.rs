//! What NuxApps does, without the interface: profiles, configuration files,
//! installers, plug-in inventory, launching and reports. Nothing here knows
//! about widgets; the slow parts run on worker threads (see `app.rs`).

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;

/// Variables NuxApps sets for its own window. Programs it starts get back what
/// the user had: After Effects needs the Vulkan layers this window leaves out.
static OWN_ENV: OnceLock<Vec<(&'static str, Option<OsString>)>> = OnceLock::new();

/// Sets `vars` for this process only. Call first thing in `main`.
pub fn set_own_env(vars: &[(&'static str, &str)], unset: &[&'static str]) {
    let saved = vars.iter().map(|(name, _)| *name).chain(unset.iter().copied())
        .map(|name| (name, std::env::var_os(name))).collect();
    if OWN_ENV.set(saved).is_err() { return; }
    for name in unset {
        // SAFETY: called at the start of main before any thread starts.
        unsafe { std::env::remove_var(name) };
    }
    for (name, value) in vars {
        if std::env::var_os(name).is_none() {
            // SAFETY: called at the start of `main`, before any other thread exists.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

/// A program outside NuxApps, with the user's own environment.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    for (name, value) in OWN_ENV.get().into_iter().flatten() {
        match value {
            Some(value) => cmd.env(name, value),
            None => cmd.env_remove(name),
        };
    }
    cmd
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineKind { #[default] Info, Ready, Command, Title, Warn, Error }

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PluginApp {
    pub name: String,
    pub detail: String,
    pub badge: String,
    pub exe: String,
    pub args: String,
    pub folder: String,
    pub uninstall: String,
    pub uninstall_args: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginEntry {
    pub name: String,
    pub detail: String,
    /// The file or folder name the plug-in tool removes; empty for what it does not own.
    pub item: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginFolder { pub label: String, pub path: String }

#[derive(Clone, Debug, PartialEq)]
pub struct Version { pub label: String, pub detail: String, pub reference: String }

#[derive(Clone, Debug, PartialEq)]
pub struct Disk { pub path: String, pub label: String }

pub static SHELL_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn local_offset_secs() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        let raw = run_capture("date", &["+%z"], None)
            .unwrap_or_default()
            .trim()
            .replace(':', "");
        if raw.len() >= 5 {
            if let (Ok(h), Ok(m)) = (raw[1..3].parse::<i64>(), raw[3..5].parse::<i64>()) {
                let sign = if raw.starts_with('-') { -1 } else { 1 };
                return sign * (h * 3600 + m * 60);
            }
        }
        0
    })
}

pub fn now_hm() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + local_offset_secs();
    let mins = secs.rem_euclid(86400) / 60;
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

pub fn log_kind(line: &str) -> LineKind {
    let t = line.trim_start();
    if t.starts_with("[ERROR]") || t.starts_with("[FAIL]") {
        LineKind::Error
    } else if t.starts_with("[WARN]") {
        LineKind::Warn
    } else if t.starts_with("[READY]")
        || t.starts_with("[DONE]")
        || t.starts_with("[OK]")
        || t.starts_with("[SAVED]")
        || t.starts_with("[RELOADED]")
        || t.starts_with("[LAUNCH]")
        || t.starts_with('>')
    {
        LineKind::Ready
    } else if t.starts_with('$') {
        LineKind::Command
    } else if t.starts_with("==") && t.ends_with("==") {
        LineKind::Title
    } else {
        LineKind::Info
    }
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\u{7}' {
                        break;
                    }
                    if n == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

pub fn clean_line(raw: &str) -> Option<String> {
    let stripped = strip_ansi(raw);
    let mut text = if stripped.contains('\r') {
        stripped
            .rsplit('\r')
            .find(|seg| !seg.trim().is_empty())
            .unwrap_or("")
            .to_string()
    } else {
        stripped
    };
    if text.contains('\t') {
        text = text.replace('\t', "    ");
    }
    let text = text.trim_end().to_string();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

pub fn read_stream<R: Read>(mut reader: R, mut on_line: impl FnMut(String)) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                    let raw_bytes: Vec<u8> = pending.drain(..=pos).collect();
                    let raw = String::from_utf8_lossy(&raw_bytes[..raw_bytes.len() - 1]).to_string();
                    on_line(raw);
                }
            }
            Err(_) => break,
        }
    }
    if !pending.is_empty() {
        let raw = String::from_utf8_lossy(&pending).to_string();
        on_line(raw);
    }
}
pub fn has_stdbuf() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        command("stdbuf")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

pub fn stream_bash_command(args: &[&str], null_stdin: bool) -> Command {
    let mut cmd = if has_stdbuf() {
        let mut c = command("stdbuf");
        c.args(["-oL", "-eL", "bash"]);
        c
    } else {
        command("bash")
    };
    cmd.args(args);
    cmd.stdin(if null_stdin {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .env("TERM", "dumb")
    .env("NO_COLOR", "1");
    cmd
}

pub struct ShellSession {
    pub id: u64,
    pub cwd: PathBuf,
    pub child: Child,
    pub stdin: ChildStdin,
}

impl Drop for ShellSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn parse_shell_marker(line: &str) -> Option<i32> {
    let t = line.trim().trim_end_matches('\r');
    let rest = t.strip_prefix('\u{1e}')?.strip_suffix('\u{1e}')?;
    let code = rest.strip_prefix("__NUX_DONE__:")?;
    code.parse::<i32>().ok()
}
#[derive(Clone)]
pub struct Profile {
    pub kind: usize,
    pub repo_url: String,
    pub repo_path: String,
    pub home: String,
    pub ext_location: String,
    pub icon_path: String,
    pub source: String,
    pub install_options: String,
    pub config_path: String,
}

pub struct AppState {
    pub profiles: Vec<Profile>,
    pub selected: usize,
    pub look: Look,
    /// Repository the License Fix card downloads its tool from.
    pub license_url: String,
}

/// Where the interface takes its colors from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorSource { #[default] Wallpaper, Accent, Editor, Picked }

/// The appearance the user chose; the names are the values in the settings file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// 0 follows the desktop, 1 is light, 2 is dark.
    pub mode: usize,
    pub source: ColorSource,
    pub picked: u32,
    /// Index in [`Look::VARIANTS`].
    pub variant: usize,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    pub text_percent: u32,
    /// The side menu shows only its icons.
    pub small_menu: bool,
}

impl Look {
    pub const MODES: [&'static str; 3] = ["auto", "light", "dark"];
    pub const VARIANTS: [&'static str; 6] = ["tonal", "vibrant", "expressive", "fidelity", "neutral", "monochrome"];
    const SOURCES: [(&'static str, ColorSource); 4] = [("wallpaper", ColorSource::Wallpaper),
        ("accent", ColorSource::Accent), ("editor", ColorSource::Editor), ("picked", ColorSource::Picked)];

    pub fn load(settings: &HashMap<String, String>) -> Self {
        let get = |key: &str| settings.get(key).map(|v| v.trim()).unwrap_or("");
        let index = |list: &[&str], key: &str| list.iter().position(|v| *v == get(key)).unwrap_or(0);
        Self {
            mode: index(&Self::MODES, "theme"),
            source: Self::SOURCES.iter().find(|s| s.0 == get("color")).map_or(ColorSource::Wallpaper, |s| s.1),
            picked: u32::from_str_radix(get("color.picked"), 16).unwrap_or(0x6750a4),
            variant: index(&Self::VARIANTS, "color.style"),
            high_contrast: get("contrast") == "high",
            reduce_motion: get("motion") == "reduced",
            text_percent: get("text").parse().unwrap_or(100).clamp(80, 150),
            small_menu: get("menu") == "small",
        }
    }

    fn lines(&self) -> String {
        let source = Self::SOURCES.iter().find(|s| s.1 == self.source).map_or("", |s| s.0);
        format!("theme={}\ncolor={source}\ncolor.picked={:06x}\ncolor.style={}\ncontrast={}\nmotion={}\ntext={}\nmenu={}\n",
            Self::MODES[self.mode], self.picked, Self::VARIANTS[self.variant],
            if self.high_contrast { "high" } else { "standard" },
            if self.reduce_motion { "reduced" } else { "full" }, self.text_percent,
            if self.small_menu { "small" } else { "wide" })
    }
}

pub fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_else(|_| ".".into())
}

pub fn default_profiles() -> Vec<Profile> {
    let home = home_dir();
    let repo = |name: &str| {
        let local = format!("{home}/{name}");
        if Path::new(&local).join("install.sh").is_file() {
            local
        } else {
            format!("{home}/other/{name}")
        }
    };
    vec![
        Profile {
            kind: 0,
            repo_url: "https://github.com/BuggingDev/PremiereNux.git".into(),
            repo_path: repo("PremiereNux"),
            home: format!("{home}/.local/share/premierenux"),
            ext_location: String::new(),
            icon_path: format!("{home}/.local/share/icons/adobe-premiere-pro-logo.png"),
            source: String::new(),
            install_options: "--yes --no-packages --cuda".into(),
            config_path: format!("{home}/.config/premierenux/premierenux.conf"),
        },
        Profile {
            kind: 1,
            repo_url: "https://github.com/BuggingDev/NuxFX.git".into(),
            repo_path: repo("NuxFX"),
            home: format!("{home}/.local/share/aegnux"),
            ext_location: String::new(),
            icon_path: format!("{home}/.local/share/icons/adobe-after-effects-logo.png"),
            source: String::new(),
            install_options: "--yes --no-packages --shared".into(),
            config_path: format!("{home}/.config/aegnux/aegnux.conf"),
        },
    ]
}

// The desktop scripts read the same flags as NuxApps. In-process effects inherit
// their editor's sockets. Only independently launched tools can choose a policy.
pub fn network_flag(prefix: &Path, role: usize) -> PathBuf {
    prefix.join([".nuxapps-premiere.offline", ".nuxapps-nuxfx.offline", ".nuxapps-tools.offline"][role])
}

pub fn network_role(exe: &Path) -> usize {
    let name = exe.file_name().unwrap_or_default();
    if name.eq_ignore_ascii_case("AfterFX.exe") || name.eq_ignore_ascii_case("aerender.exe") { 1 }
    else if name.eq_ignore_ascii_case("Adobe Premiere Pro.exe") { 0 }
    else { 2 }
}

pub fn network_helper() -> std::io::Result<PathBuf> {
    bundled_helper("nux-run", include_bytes!(concat!(env!("OUT_DIR"), "/nux-run")))
}

/// Writes what the editors' launchers start to pick up new fonts. `nux-fonts`
/// goes last: launchers look for it.
pub fn font_watcher() -> std::io::Result<()> {
    let change = include_bytes!(concat!(env!("OUT_DIR"), "/font-change.exe"));
    if change.is_empty() { return Ok(()) }
    bundled_helper("font-change.exe", change)?;
    bundled_helper("fonts.py", include_bytes!("fonts.py"))?;
    bundled_helper("nux-fonts", include_bytes!(concat!(env!("OUT_DIR"), "/nux-fonts")))?;
    Ok(())
}

fn bundled_helper(name: &str, contents: &[u8]) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = PathBuf::from(home_dir()).join(".local/share/nuxapps");
    let helper = dir.join(name);
    if fs::read(&helper).is_ok_and(|bytes| bytes == contents) { return Ok(helper); }
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{name}-{}", std::process::id()));
    let mut out = fs::OpenOptions::new().create_new(true).write(true).mode(0o755).open(&tmp)?;
    out.write_all(contents)?;
    drop(out);
    fs::rename(&tmp, &helper)?;
    Ok(helper)
}

pub fn network_mode(prefix: &Path, role: usize) -> &'static str {
    if network_flag(prefix, role).try_exists().unwrap_or(true) { "offline" } else { "online" }
}

pub fn set_network(prefix: &Path, role: usize, offline: bool) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if !prefix.join("system.reg").is_file() {
        return Err(std::io::Error::other("Install the application first."));
    }
    let flag = network_flag(prefix, role);
    if offline {
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(flag)?;
    } else {
        fs::remove_file(flag)?;
    }
    Ok(())
}
pub fn app_settings_path() -> PathBuf {
    PathBuf::from(home_dir()).join(".config/nuxapps/nuxapps.conf")
}

pub fn load_settings() -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(app_settings_path()) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
    map
}

pub fn write_settings(state: &AppState) {
    let path = app_settings_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut out = String::new();
    out.push_str(&format!("selected={}\n", state.selected));
    out.push_str(&format!("license.url={}\n", state.license_url));
    out.push_str(&state.look.lines());
    for (prefix, p) in [("premiere", &state.profiles[0]), ("nuxfx", &state.profiles[1])] {
        out.push_str(&format!("{prefix}.repo={}\n", p.repo_path));
        out.push_str(&format!("{prefix}.home={}\n", p.home));
        out.push_str(&format!("{prefix}.ext={}\n", p.ext_location));
        out.push_str(&format!("{prefix}.icon={}\n", p.icon_path));
        out.push_str(&format!("{prefix}.source={}\n", p.source));
        out.push_str(&format!("{prefix}.options={}\n", p.install_options));
    }
    // Written beside it and swapped in, so a full disk cannot empty the settings.
    let new = path.with_extension("conf.new");
    if fs::write(&new, out).and_then(|_| fs::rename(&new, &path)).is_err() { let _ = fs::remove_file(new); }
}

pub fn load_state() -> AppState {
    let settings = load_settings();
    let home = home_dir();
    let mut profiles = default_profiles();
    for (i, prefix) in ["premiere", "nuxfx"].iter().enumerate() {
        let p = &mut profiles[i];
        if let Some(v) = settings.get(&format!("{prefix}.repo")) {
            if !v.is_empty() {
                p.repo_path = v.clone();
            }
        }
        if let Some(v) = settings.get(&format!("{prefix}.home")) {
            if !v.is_empty() {
                p.home = v.clone();
            }
        }
        if let Some(v) = settings.get(&format!("{prefix}.ext")) {
            p.ext_location = v.clone();
        }
        if let Some(v) = settings.get(&format!("{prefix}.icon")) {
            let old_premiere = format!("{home}/.local/share/icons/adobe-premiere-pro.png");
            if *prefix == "premiere" && v == &old_premiere {
                p.icon_path = format!("{home}/.local/share/icons/adobe-premiere-pro-logo.png");
            } else if *prefix == "nuxfx" && v.is_empty() {
            } else {
                p.icon_path = v.clone();
            }
        }
        if let Some(v) = settings.get(&format!("{prefix}.source")) {
            p.source = v.clone();
        }
        if let Some(v) = settings.get(&format!("{prefix}.options")) {
            p.install_options = v.clone();
        } else if i == 1 && expand_path(&p.config_path).exists() && !shared_config(p) {
            p.install_options = "--yes --no-packages".into();
        }
    }
    let selected = settings
        .get("selected")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n < profiles.len())
        .unwrap_or(0);
    let license_url = settings.get("license.url").cloned().unwrap_or_default();
    AppState { profiles, selected, look: Look::load(&settings), license_url }
}

pub fn expand_path(value: &str) -> PathBuf {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("~/") {
        PathBuf::from(home_dir()).join(rest)
    } else if value == "~" {
        PathBuf::from(home_dir())
    } else {
        PathBuf::from(value)
    }
}

pub fn shq(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn config_key_for_home(kind: usize) -> &'static str {
    if kind == 0 { "PRNUX_HOME" } else { "AEGNUX_HOME" }
}

pub fn read_config_values(profile: &Profile) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(expand_path(&profile.config_path)) {
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim_start().starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                if !key.is_empty() {
                    map.insert(key.to_string(), value.to_string());
                }
            }
        }
    }
    map
}

pub fn config_path_value(
    cfg: &HashMap<String, String>,
    key: &str,
    default: PathBuf,
) -> PathBuf {
    match cfg.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(v) => expand_path(v.trim_matches(['\'', '"'])),
        None => default,
    }
}

pub fn effective_home(profile: &Profile, cfg: &HashMap<String, String>) -> PathBuf {
    config_path_value(cfg, config_key_for_home(profile.kind), expand_path(&profile.home))
}

pub fn effective_prefix(profile: &Profile, cfg: &HashMap<String, String>) -> PathBuf {
    config_path_value(cfg, "WINEPREFIX", effective_home(profile, cfg).join("wineprefix"))
}

pub fn effective_runner(_profile: &Profile, cfg: &HashMap<String, String>, home: &Path) -> PathBuf {
    config_path_value(cfg, "WINE_BIN_DIR", home.join("runner/bin"))
}

pub fn effective_log_dir(kind: usize, cfg: &HashMap<String, String>, home: &Path) -> PathBuf {
    let key = if kind == 0 { "PRNUX_LOG_DIR" } else { "AEGNUX_LOG_DIR" };
    config_path_value(cfg, key, home.join("logs"))
}

pub fn profile_env(profile: &Profile) -> Vec<(String, String)> {
    let cfg = read_config_values(profile);
    let home = effective_home(profile, &cfg);
    let home_s = home.to_string_lossy().to_string();
    let runner = effective_runner(profile, &cfg, &home);
    let prefix = effective_prefix(profile, &cfg);
    let mut vars: Vec<(String, String)> = Vec::new();
    if profile.kind == 0 {
        vars.push(("PRNUX_HOME".into(), home_s));
        vars.push(("WINEPREFIX".into(), prefix.to_string_lossy().to_string()));
        vars.push(("WINE_BIN_DIR".into(), runner.to_string_lossy().to_string()));
        vars.push(("DZN_PREFIX".into(), config_path_value(&cfg, "DZN_PREFIX", home.join("dzn")).to_string_lossy().to_string()));
        vars.push(("PRNUX_GL_PREFIX".into(), config_path_value(&cfg, "PRNUX_GL_PREFIX", home.join("mesa-gl")).to_string_lossy().to_string()));
        vars.push(("PRNUX_LOG_DIR".into(), effective_log_dir(0, &cfg, &home).to_string_lossy().to_string()));
        if let Some(pp) = cfg.get("PP_DIR").map(|v| v.trim()).filter(|v| !v.is_empty()) {
            vars.push(("PP_DIR".into(), expand_path(pp).to_string_lossy().to_string()));
        }
    } else {
        vars.push(("AEGNUX_HOME".into(), home_s));
        vars.push(("WINEPREFIX".into(), prefix.to_string_lossy().to_string()));
        vars.push(("WINE_BIN_DIR".into(), runner.to_string_lossy().to_string()));
        vars.push(("AE_DIR".into(), config_path_value(&cfg, "AE_DIR", home.join("AE")).to_string_lossy().to_string()));
        vars.push(("DZN_PREFIX".into(), config_path_value(&cfg, "DZN_PREFIX", home.join("dzn")).to_string_lossy().to_string()));
        vars.push(("AEGNUX_GL_PREFIX".into(), config_path_value(&cfg, "AEGNUX_GL_PREFIX", home.join("mesa-gl")).to_string_lossy().to_string()));
        vars.push(("AEGNUX_LAYER_DIR".into(), config_path_value(&cfg, "AEGNUX_LAYER_DIR", home.join("layer")).to_string_lossy().to_string()));
        vars.push(("AEGNUX_LOG_DIR".into(), effective_log_dir(1, &cfg, &home).to_string_lossy().to_string()));
        vars.push(("AEGNUX_TEST_DIR".into(), config_path_value(&cfg, "AEGNUX_TEST_DIR", home.join("tests")).to_string_lossy().to_string()));
    }
    vars
}

pub fn apply_profile_env(cmd: &mut Command, profile: &Profile) {
    for (key, value) in profile_env(profile) {
        cmd.env(key, value);
    }
}

pub fn run_capture(program: &str, args: &[&str], cwd: Option<&Path>) -> Option<String> {
    let mut cmd = command(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn read_config(profile: &Profile) -> String {
    let path = expand_path(&profile.config_path);
    let text = fs::read_to_string(path).unwrap_or_default();
    if text.ends_with('\n') {
        text
    } else if text.is_empty() {
        String::new()
    } else {
        format!("{text}\n")
    }
}

pub struct FieldDef {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: i32,
    pub placeholder: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

pub const FIELD_TEXT: i32 = 0;
pub const FIELD_CHOICE: i32 = 1;

// The first entry is the default: its name, and the value that means the same as
// none. It gets no button; the others do.
pub const CHOICE_DISPLAY: &[(&str, &str)] = &[("Auto", "auto"), ("X11", "x11"), ("Wayland", "wayland")];
pub const CHOICE_WAYLAND: &[(&str, &str)] = &[("Auto", "auto"), ("X11 (0)", "0"), ("Wayland (1)", "1")];
pub const CHOICE_VULKAN: &[(&str, &str)] = &[("Auto", "auto"), ("DZN (Direct3D 12)", "dzn"), ("System", "system")];
pub const CHOICE_PREVIEW: &[(&str, &str)] = &[("Keep current", ""), ("Full (1)", "1"), ("Half (2)", "2"), ("Quarter (4)", "4")];
pub const CHOICE_AUDIO_LATENCY: &[(&str, &str)] = &[("Sound server", ""), ("10 ms", "10"), ("20 ms", "20"), ("40 ms", "40")];
pub const CHOICE_CPU_WAKE: &[(&str, &str)] = &[("0", "0"), ("2 (also C1E)", "2"), ("Off", "off")];
pub const CHOICE_KEEPALIVE: &[(&str, &str)] = &[("Auto", "auto"), ("Off (0)", "0"), ("On (1)", "1")];
pub const CHOICE_OFF: &[(&str, &str)] = &[("Off", "0"), ("Off (0)", "0"), ("On (1)", "1")];
pub const CHOICE_ON: &[(&str, &str)] = &[("On", "1"), ("On (1)", "1"), ("Off (0)", "0")];

pub fn premiere_schema() -> &'static [FieldDef] {
    &[
        FieldDef { key: "PRNUX_HOME", label: "Install folder", description: "PremiereNux data folder.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux", options: &[] },
        FieldDef { key: "WINEPREFIX", label: "Wine prefix", description: "Use the PremiereNux prefix for shared effects. Close both editors before changing paths.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/wineprefix", options: &[] },
        FieldDef { key: "WINE_BIN_DIR", label: "Wine runner folder", description: "Folder with the Wine binaries and wineserver.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/runner/bin", options: &[] },
        FieldDef { key: "PP_DIR", label: "Premiere program folder", description: "Premiere Pro folder in the prefix. Leave empty to find it automatically.", kind: FIELD_TEXT, placeholder: "drive_c/Program Files/Adobe/Adobe Premiere Pro 2026", options: &[] },
        FieldDef { key: "DZN_PREFIX", label: "DZN driver folder", description: "Vulkan driver folder for the Direct3D 12 route.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/dzn", options: &[] },
        FieldDef { key: "PRNUX_GL_PREFIX", label: "OpenGL driver folder", description: "Mesa OpenGL driver folder for the Direct3D 12 route.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/mesa-gl", options: &[] },
        FieldDef { key: "PRNUX_LOG_DIR", label: "Log folder", description: "Folder for PremiereNux logs.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/logs", options: &[] },
        FieldDef { key: "PRNUX_DISPLAY", label: "Display driver", description: "Wine display driver. Auto uses X11 when an X server is present.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_DISPLAY },
        FieldDef { key: "PRNUX_VULKAN", label: "Vulkan driver", description: "Auto uses DZN on Direct3D 12 hosts and the system driver elsewhere.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_VULKAN },
        FieldDef { key: "PRNUX_PREVIEW_DIVISOR", label: "Preview resolution", description: "Sequence preview resolution at launch: full, half, or quarter.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_PREVIEW },
        FieldDef { key: "PRNUX_AUDIO_LATENCY", label: "Audio buffer", description: "Requested sound server buffer size in milliseconds.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_AUDIO_LATENCY },
        FieldDef { key: "PRNUX_SURFACE_FLUSH_MS", label: "Surface flush interval (ms)", description: "How often gdiplus hands drawn content to the screen. 0 turns it off.", kind: FIELD_TEXT, placeholder: "1", options: &[] },
        FieldDef { key: "PRNUX_THREAD_HINTS", label: "Thread priority hints", description: "Give playback and interface threads a short time slice.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_PRESENT_FIX", label: "Vulkan present layer", description: "Use the Vulkan layer that presents frames on time.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_STRIP_FIX", label: "Monitor seam correction", description: "Premiere 27 monitor seam correction in the X11 drop library.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_CPU_WAKE_US", label: "CPU idle wake limit", description: "Idle states Premiere can use while it runs. Off leaves them alone.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_CPU_WAKE },
        FieldDef { key: "PRNUX_TIMER_SLACK_NS", label: "Timer slack (ns)", description: "Timer slack for Premiere processes. 0 uses the kernel default.", kind: FIELD_TEXT, placeholder: "1", options: &[] },
        FieldDef { key: "PRNUX_DISABLE_CUDA", label: "Disable CUDA", description: "On hides the CUDA bridge. Premiere then renders in software.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "PRNUX_DARK_MENU", label: "Dark menus and dialogs", description: "Color Wine menus, window frames and dialogs dark.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_LOCALE_FIX", label: "Locale fix", description: "Run Premiere with en_US.UTF-8 under a Turkish locale.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_WINEDEBUG", label: "Wine debug channels", description: "Wine debug channels, for example -all or +seh.", kind: FIELD_TEXT, placeholder: "-all", options: &[] },
        FieldDef { key: "PRNUX_EXTRA_OVERRIDES", label: "Extra DLL overrides", description: "Extra WINEDLLOVERRIDES entries, separated by semicolons.", kind: FIELD_TEXT, placeholder: "dwrite=n,b", options: &[] },
        FieldDef { key: "PRNUX_START_PROJECT", label: "Project to open at start", description: "Open this project in place of the Home screen.", kind: FIELD_TEXT, placeholder: "/path/to/project.prproj", options: &[] },
        FieldDef { key: "PRNUX_IMPORT_CONVERT", label: "Make editing copies on Import", description: "Create editing copies for files Premiere cannot import itself.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "PRNUX_MEDIA_OUTPUT", label: "Editing copies folder", description: "Where Import puts its editing copies.", kind: FIELD_TEXT, placeholder: "~/.local/share/premierenux/editing-copies", options: &[] },
        FieldDef { key: "PRNUX_IMPORT_JOIN", label: "Join presets on import", description: "Import many preset files as one step.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
    ]
}

pub fn nuxfx_schema() -> &'static [FieldDef] {
    &[
        FieldDef { key: "AEGNUX_HOME", label: "Install folder", description: "NuxFX data folder.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux", options: &[] },
        FieldDef { key: "WINEPREFIX", label: "Wine prefix", description: "Use the PremiereNux prefix for shared effects. Close both editors before changing paths.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/wineprefix", options: &[] },
        FieldDef { key: "WINE_BIN_DIR", label: "Wine runner folder", description: "Folder with the Wine binaries and wineserver.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/runner/bin", options: &[] },
        FieldDef { key: "AE_DIR", label: "After Effects program folder", description: "Folder that contains AfterFX.exe.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/AE", options: &[] },
        FieldDef { key: "AEGNUX_LAYER_DIR", label: "Vulkan layer folder", description: "Folder for the NuxFX Vulkan layer.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/layer", options: &[] },
        FieldDef { key: "AEGNUX_LOG_DIR", label: "Log folder", description: "Folder for NuxFX logs.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/logs", options: &[] },
        FieldDef { key: "AEGNUX_TEST_DIR", label: "Test folder", description: "Folder for NuxFX tests.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/tests", options: &[] },
        FieldDef { key: "DZN_PREFIX", label: "DZN driver folder", description: "Vulkan driver folder for the Direct3D 12 route.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/dzn", options: &[] },
        FieldDef { key: "AEGNUX_GL_PREFIX", label: "OpenGL driver folder", description: "Mesa OpenGL driver folder for the Direct3D 12 route.", kind: FIELD_TEXT, placeholder: "~/.local/share/aegnux/mesa-gl", options: &[] },
        FieldDef { key: "AEGNUX_D3D12_LIBDIR", label: "GPU driver folder", description: "Folder with the user-space GPU libraries for Direct3D 12.", kind: FIELD_TEXT, placeholder: "/usr/lib/wsl/lib", options: &[] },
        FieldDef { key: "AEGNUX_WAYLAND", label: "Display driver", description: "Wine display driver. Auto uses X11 when an X server is present.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_WAYLAND },
        FieldDef { key: "AEGNUX_VULKAN", label: "Vulkan driver", description: "Auto uses DZN on Direct3D 12 hosts and the system driver elsewhere.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_VULKAN },
        FieldDef { key: "AEGNUX_OPENCL", label: "AMD OpenCL rendering", description: "Use AMD OpenCL when the ROCm ICD is available.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_DISABLE_CUDA", label: "Disable CUDA", description: "Turn CUDA off for After Effects. Rendering then uses software.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_FORCE_DIRECTX_COMPUTE", label: "Force DirectX compute", description: "Use the DirectX GPU mode on the AMD OpenCL route.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_VIRTUAL_DESKTOP", label: "Virtual desktop", description: "Auto, 0 (off), 1 (on), or a size such as 1920x1080.", kind: FIELD_TEXT, placeholder: "auto", options: &[] },
        FieldDef { key: "AEGNUX_DIRECTX_DISPLAY", label: "DirectX display", description: "Keep After Effects' DirectX display on.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_GL_DISPLAY", label: "OpenGL display", description: "Keep After Effects' OpenGL display path on.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_SCR_AT_STARTUP", label: "Compatibility report at startup", description: "Show the System Compatibility Report at startup.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_SYSTEM_GL", label: "Use system OpenGL", description: "Use the distribution OpenGL even when a local driver exists.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_NATIVE_LAUNCH", label: "Native launcher", description: "Apply timing and read-ahead hints to After Effects.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_TIMER_SLACK_NS", label: "Timer slack (ns)", description: "0 keeps the system value.", kind: FIELD_TEXT, placeholder: "1", options: &[] },
        FieldDef { key: "AEGNUX_PREFETCH_MB", label: "Read-ahead (MiB)", description: "Read startup modules into the file cache. 0 disables this, up to 256 MiB.", kind: FIELD_TEXT, placeholder: "64", options: &[] },
        FieldDef { key: "AEGNUX_CUDA_CACHE", label: "CUDA buffer reuse", description: "Experimental. Reuse pinned buffers with the PremiereNux frame library.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_GL_UPLOAD", label: "OpenGL uploads", description: "Experimental. Upload large textures through buffer objects.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_FETCH_UCRT", label: "Microsoft runtime", description: "Download Microsoft's missing runtime at the next start. After Effects 2027 needs it.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_REP_MOVSB", label: "Keep rep movsb memcpy", description: "Keep glibc's rep movsb memory copy on Direct3D 12.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_HIDE_HOME_SCREEN", label: "Hide Home screen", description: "Turn the empty HTML Home screen off.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_COACHMARKS", label: "First-start tips", description: "Show the first-start tips and coach marks.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_DEFAULT_FONT", label: "Copy Myriad Pro default font", description: "Copy After Effects' default font into the prefix.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_NULL_AUDIO", label: "Silent audio server", description: "Give After Effects a silent sound server of its own.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_SOUND_KEEPALIVE", label: "Sound keep-alive", description: "Keep the sound output awake for RAM preview.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_KEEPALIVE },
        FieldDef { key: "AEGNUX_AUDIO_DEVICES", label: "Audio devices", description: "Off tells After Effects it has no audio device.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_ON },
        FieldDef { key: "AEGNUX_WINEDEBUG", label: "Wine debug channels", description: "Wine debug channels for After Effects.", kind: FIELD_TEXT, placeholder: "err+module,err+d3d,err+dxgi,err+vulkan,warn+d3d,err+seh", options: &[] },
        FieldDef { key: "AEGNUX_EXTRA_OVERRIDES", label: "Extra DLL overrides", description: "Extra WINEDLLOVERRIDES entries, separated by semicolons.", kind: FIELD_TEXT, placeholder: "dwrite=b", options: &[] },
        FieldDef { key: "AEGNUX_APIVER_LAYER", label: "apiVersion layer", description: "Enable the optional apiVersion Vulkan layer.", kind: FIELD_CHOICE, placeholder: "", options: CHOICE_OFF },
        FieldDef { key: "AEGNUX_WINE_VERSION", label: "Wine version", description: "Pin a Wine build such as 11.23. Empty uses the newest build.", kind: FIELD_TEXT, placeholder: "11.23", options: &[] },
        FieldDef { key: "MESA_SRC", label: "Mesa source folder", description: "Mesa source tree used when building drivers.", kind: FIELD_TEXT, placeholder: "~/src/mesa-25.2.8", options: &[] },
        FieldDef { key: "MESA_BUILD", label: "Mesa build folder", description: "Mesa build folder used when building drivers.", kind: FIELD_TEXT, placeholder: "~/src/mesa-25.2.8/build", options: &[] },
        FieldDef { key: "AE_VERSION", label: "After Effects version", description: "Optional After Effects version override.", kind: FIELD_TEXT, placeholder: "auto", options: &[] },
    ]
}

pub fn config_schema(kind: usize) -> &'static [FieldDef] {
    if kind == 0 { premiere_schema() } else { nuxfx_schema() }
}

pub fn default_config_path_value(kind: usize, key: &str, home: &Path, prefix: &Path) -> Option<String> {
    let path = match (kind, key) {
        (_, "WINEPREFIX") => Some(prefix.to_path_buf()),
        (0, "PRNUX_HOME") | (1, "AEGNUX_HOME") => Some(home.to_path_buf()),
        (_, "WINE_BIN_DIR") => Some(home.join("runner/bin")),
        (_, "DZN_PREFIX") => Some(home.join("dzn")),
        (0, "PRNUX_GL_PREFIX") | (1, "AEGNUX_GL_PREFIX") => Some(home.join("mesa-gl")),
        (0, "PRNUX_LOG_DIR") | (1, "AEGNUX_LOG_DIR") => Some(home.join("logs")),
        (1, "AE_DIR") => Some(home.join("AE")),
        (1, "AEGNUX_LAYER_DIR") => Some(home.join("layer")),
        (1, "AEGNUX_TEST_DIR") => Some(home.join("tests")),
        (1, "AEGNUX_D3D12_LIBDIR") => Some(PathBuf::from("/usr/lib/wsl/lib")),
        (1, "MESA_SRC") => Some(PathBuf::from(home_dir()).join("src/mesa-25.2.8")),
        (1, "MESA_BUILD") => Some(PathBuf::from(home_dir()).join("src/mesa-25.2.8/build")),
        (0, "PRNUX_MEDIA_OUTPUT") => Some(home.join("editing-copies")),
        _ => None,
    };
    path.map(|p| p.to_string_lossy().to_string())
}
#[derive(Clone)]
pub struct ConfigField {
    pub def: &'static FieldDef,
    pub value: String,
    /// What counts while the file has no value.
    pub default: String,
}

/// Where the installer put things. Without these the editor is not found, so they have no reset.
const INSTALLED_PLACES: [&str; 6] = ["PRNUX_HOME", "AEGNUX_HOME", "WINEPREFIX", "WINE_BIN_DIR", "PP_DIR", "AE_DIR"];

impl ConfigField {
    pub fn can_reset(&self) -> bool { !INSTALLED_PLACES.contains(&self.def.key) }

    /// Whether `value` means the same as no value in the file.
    pub fn is_default(&self, value: &str) -> bool {
        let value = value.trim();
        self.can_reset() && (value.is_empty() || value == self.default)
    }

    /// Whether two values of this field mean the same.
    pub fn same(&self, a: &str, b: &str) -> bool { a.trim() == b.trim() || self.is_default(a) && self.is_default(b) }
}

pub fn build_config_fields_with_values(
    profile: &Profile,
    values: &HashMap<String, String>,
    drafts: Option<&HashMap<String, String>>,
) -> Vec<ConfigField> {
    let home = config_path_value(values, config_key_for_home(profile.kind), expand_path(&profile.home));
    let prefix = config_path_value(values, "WINEPREFIX", home.join("wineprefix"));
    config_schema(profile.kind)
        .iter()
        .map(|def| {
            let mut value = values.get(def.key).cloned().unwrap_or_default();
            let default = if def.kind == FIELD_CHOICE { def.options[0].1.to_string() }
                else { default_config_path_value(profile.kind, def.key, &home, &prefix).unwrap_or_default() };
            if value.trim().is_empty() { value = default.clone() }
            if let Some(draft) = drafts.and_then(|d| d.get(def.key)) {
                value = draft.clone();
            }
            ConfigField { def, value, default }
        })
        .collect()
}

pub fn write_config_values(profile: &Profile, values: &HashMap<String, String>) -> Result<PathBuf, String> {
    let path = expand_path(&profile.config_path);
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let schema = config_schema(profile.kind);
    let known: std::collections::HashSet<&str> = schema.iter().map(|d| d.key).collect();
    let mut emitted: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    for raw in existing.lines() {
        let line = raw.trim_end_matches('\r');
        let key = if line.trim_start().starts_with('#') {
            None
        } else {
            line.split_once('=').map(|(k, _)| k.trim().to_string())
        };
        if let Some(key) = key {
            if known.contains(key.as_str()) {
                if !emitted.insert(key.clone()) {
                    continue;
                }
                if let Some(value) = values.get(&key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
                    lines.push(format!("{key}={value}"));
                }
                continue;
            }
        }
        lines.push(line.to_string());
    }
    for def in schema {
        if !emitted.contains(def.key) {
            if let Some(value) = values.get(def.key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
                lines.push(format!("{}={}", def.key, value));
            }
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let result = if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).and_then(|_| fs::write(&path, out))
    } else {
        fs::write(&path, out)
    };
    result.map(|_| path.clone()).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn refresh_status(profile: &Profile) -> (String, bool, bool) {
    refresh_status_with(profile, true)
}

// File checks only: no git processes on the UI thread when a profile opens.
pub fn refresh_status_fast(profile: &Profile) -> (String, bool, bool) {
    refresh_status_with(profile, false)
}

pub fn git_head_short(repo: &Path) -> Option<String> {
    let git = repo.join(".git");
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let hash = if let Some(reference) = head.strip_prefix("ref: ") {
        fs::read_to_string(git.join(reference)).ok()?.trim().to_string()
    } else {
        head.to_string()
    };
    if hash.len() >= 7 && hash.bytes().take(7).all(|b| b.is_ascii_hexdigit()) {
        Some(hash[..7].to_string())
    } else {
        None
    }
}

pub fn refresh_status_with(profile: &Profile, use_git: bool) -> (String, bool, bool) {
    let repo = expand_path(&profile.repo_path);
    let repo_missing = !repo.join("install.sh").is_file();
    let cfg = read_config_values(profile);
    let home = effective_home(profile, &cfg);
    let installed = effective_prefix(profile, &cfg).join("system.reg").is_file()
        && effective_runner(profile, &cfg, &home).join("wine").is_file()
        && if profile.kind == 0 {
            home.join("scripts/launch_premiere.sh").is_file()
                && (config_path_value(&cfg, "PP_DIR", PathBuf::new()).join("Adobe Premiere Pro.exe").is_file()
                || read_sorted_entries(&effective_prefix(profile, &cfg).join("drive_c/Program Files/Adobe"))
                    .iter().any(|(_, dir)| dir.join("Adobe Premiere Pro.exe").is_file()))
        } else {
            repo.join("scripts/launch_ae.sh").is_file() && config_path_value(&cfg, "AE_DIR", home.join("AE")).join("AfterFX.exe").is_file()
        };
    let repo_state = if repo_missing {
        "repo missing".to_string()
    } else if !use_git {
        format!("repo {}", git_head_short(&repo).unwrap_or_else(|| "...".into()))
    } else {
        let hash = run_capture("git", &["-C", &repo.to_string_lossy(), "rev-parse", "--short", "HEAD"], None)
            .unwrap_or_else(|| "?".into());
        let dirty = run_capture(
            "git",
            &["-C", &repo.to_string_lossy(), "status", "--porcelain", "--untracked-files=no"],
            None,
        )
        .map(|s| !s.is_empty())
        .unwrap_or(false);
        format!("repo {}{}", hash, if dirty { " (modified)" } else { "" })
    };
    (
        format!(
            "{}  /  {}",
            if installed && profile.kind == 1 && shared_config(profile)
                && cfg.get("AEGNUX_FETCH_UCRT").is_some_and(|v| v == "1")
                && needs_ucrt(&effective_prefix(profile, &cfg)) {
                "First launch needs Microsoft UCRT"
            } else if installed { "Installed" } else { "Not installed" },
            repo_state
        ),
        repo_missing,
        installed,
    )
}

pub fn check_updates(profile: &Profile) -> (bool, usize, String) {
    let repo = expand_path(&profile.repo_path);
    if !repo.is_dir() {
        return (false, 0, String::new());
    }
    let repo_s = repo.to_string_lossy().to_string();
    let prefix = effective_prefix(profile, &read_config_values(profile));
    if network_mode(&prefix, profile.kind) == "online" {
        let _ = command("timeout")
        .args(["8", "git", "-C", &repo_s, "fetch", "--quiet", "origin"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    }
    let (count, commits) = new_commits(&repo, "HEAD");
    (count > 0, count, commits)
}

/// Changes to these alone are no update: nothing that is installed comes from them.
const NO_UPDATE: [&str; 9] = [":(exclude,glob)**/*.md", ":(exclude,glob)**/LICENSE*", ":(exclude)NOTICE", ":(exclude)docs", ":(exclude)tests",
    ":(exclude)assets/readme", ":(exclude).github", ":(exclude).vscode", ":(exclude,glob)**/.git*"];

/// Commits of the upstream branch after `base` that change the program: their
/// number and the newest of them.
pub fn new_commits(repo: &Path, base: &str) -> (usize, String) {
    let repo = repo.to_string_lossy();
    let range = format!("{base}..@{{u}}");
    let git = |args: &[&str]| run_capture("git", &[&["-C", &*repo][..], args, &[&*range, "--", "."], &NO_UPDATE].concat(), None);
    let count = git(&["rev-list", "--count", "--no-merges"]).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    (count, if count > 0 { git(&["log", "--oneline", "--no-merges", "--max-count=8"]).unwrap_or_default() } else { String::new() })
}

/// Built by GitHub for get.sh, and not on this computer.
pub const RELEASE: bool = option_env!("NUXAPPS_RELEASE").is_some();
pub const BUILT_FROM: Option<&str> = option_env!("NUXAPPS_COMMIT");
const RELEASES: &str = "https://github.com/BuggingDev/AdobeNuxApp/releases/latest/download";

/// The newest release, when it was built from another commit than this program:
/// the number of its changes and the changes.
pub fn check_release() -> (usize, String) {
    let about = run_capture("curl", &["-fsSL", "--max-time", "12", &format!("{RELEASES}/nuxapps.txt")], None).unwrap_or_default();
    release_changes(&about, BUILT_FROM.unwrap_or_default())
}

fn release_changes(about: &str, built: &str) -> (usize, String) {
    let Some((head, changes)) = about.split_once("\n\n") else { return (0, String::new()) };
    let commit = head.lines().find_map(|l| l.strip_prefix("commit ")).unwrap_or_default();
    if commit.len() != 40 || commit == built { return (0, String::new()) }
    let changes: Vec<&str> = changes.lines().filter(|l| !l.is_empty()).collect();
    (changes.len().max(1), changes.iter().take(8).copied().collect::<Vec<_>>().join("\n"))
}

/// get.sh downloads, checks and installs the newest release.
pub fn release_command() -> String { format!("sh -c {}", shq(include_str!("../get.sh"))) }

fn own_files() -> [PathBuf; 3] {
    let data = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map_or_else(|| PathBuf::from(home_dir()).join(".local/share"), PathBuf::from);
    [own_program(), data.join("icons/nuxapps.svg"), data.join("applications/nuxapps.desktop")]
}

fn refresh_menu(entry: &Path) {
    let _ = command("update-desktop-database").arg("-q").arg(entry.parent().unwrap_or(entry)).stderr(Stdio::null()).status();
}

/// Whether this is the program that the menu entry starts.
pub fn runs_installed() -> bool {
    std::env::current_exe().and_then(fs::canonicalize).is_ok_and(|me| fs::canonicalize(own_program()).is_ok_and(|own| own == me))
}

/// Puts this program where the menu entry expects it.
pub fn install_self() -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let [program, icon, entry] = own_files();
    for file in [&program, &icon, &entry] { fs::create_dir_all(file.parent().unwrap_or(file))? }
    if !runs_installed() {
        // A new file under the same name, so a NuxApps that is open keeps running.
        let new = program.with_extension("new");
        fs::copy(std::env::current_exe()?, &new)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
        fs::rename(&new, &program)?;
    }
    fs::write(&icon, include_str!("../assets/nuxapps.svg"))?;
    fs::write(&entry, format!("[Desktop Entry]\nType=Application\nName=NuxApps\nComment=Manage After Effects and Premiere Pro\nExec=\"{}\"\nIcon={}\nCategories=AudioVideo;Video;AudioVideoEditing;\nTerminal=false\n",
        program.display(), icon.display()))?;
    refresh_menu(&entry);
    Ok(())
}

pub fn remove_self() -> std::io::Result<()> {
    let files = own_files();
    for file in &files {
        match fs::remove_file(file) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e), _ => {} }
    }
    refresh_menu(&files[2]);
    Ok(())
}

/// The checkout this program was built from, while it is still there.
pub fn own_repo() -> Option<PathBuf> {
    if RELEASE { return None }
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    (repo.join("install.sh").is_file() && repo.join(".git").exists()).then_some(repo)
}

/// New commits since this program was built. `install.sh` writes the commit into
/// it, so a checkout that was pulled but not built counts as an update too.
pub fn check_own_updates(repo: &Path) -> (usize, String) {
    let path = repo.to_string_lossy();
    let _ = command("timeout").args(["8", "git", "-C", &path, "fetch", "--quiet", "origin"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let built = BUILT_FROM.filter(|c| !c.is_empty()
        && run_capture("git", &["-C", &path, "cat-file", "-e", &format!("{c}^{{commit}}")], None).is_some());
    new_commits(repo, built.unwrap_or("HEAD"))
}

/// A start from the menu may not have rustup's folder in PATH.
pub fn own_update_command(repo: &Path) -> String {
    format!("set -e; cd {}; export PATH=\"$PATH:$HOME/.cargo/bin\"; echo 'Pulling...'; git pull --ff-only; sh ./install.sh",
        shq(&repo.to_string_lossy()))
}

/// Where the program is installed.
pub fn own_program() -> PathBuf { PathBuf::from(home_dir()).join(".local/bin/nuxapps") }

pub fn change_summary(commits: &str) -> String {
    let msgs: Vec<String> = commits
        .lines()
        .filter_map(|line| line.split_once(' ').map(|(_, msg)| msg.trim().to_string()))
        .filter(|msg| !msg.is_empty())
        .take(2)
        .collect();
    if msgs.is_empty() {
        String::new()
    } else {
        format!("Includes: {}", msgs.join(", "))
    }
}

pub fn split_shell_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                    any = true;
                } else if c.is_whitespace() {
                    if any || !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                        any = false;
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if any || !cur.is_empty() {
        words.push(cur);
    }
    words
}

pub fn desktop_quote(s: &str) -> String {
    if s.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '$' | '`' | '\\' | ';' | '&' | '|')) {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

pub fn patch_premiere_exec(exec: &str, ext: &str) -> String {
    if !exec.contains("launch_premiere.sh") {
        return exec.to_string();
    }
    let words = split_shell_words(exec);
    let mut kept: Vec<String> = Vec::new();
    let mut skip = false;
    for w in words {
        if skip {
            skip = false;
            continue;
        }
        if w == "--ext-location" {
            skip = true;
            continue;
        }
        if w.starts_with("--ext-location=") {
            continue;
        }
        kept.push(w);
    }
    if !ext.trim().is_empty() {
        if let Some(pos) = kept.iter().position(|w| w.contains("launch_premiere.sh")) {
            kept.insert(pos + 1, "--ext-location".into());
            kept.insert(pos + 2, desktop_quote(ext.trim()));
        }
    }
    kept.join(" ")
}

pub fn patch_desktop_file(path: &Path, profile: &Profile) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let icon = if profile.icon_path.trim().is_empty() {
        "video-x-generic".to_string()
    } else {
        profile.icon_path.trim().to_string()
    };
    let mut section = String::new();
    let mut lines: Vec<String> = Vec::new();
    let mut icon_seen = false;
    let mut has_main = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed.to_string();
            if section == "[Desktop Entry]" {
                has_main = true;
            }
            lines.push(line.to_string());
            continue;
        }
        if section == "[Desktop Entry]" {
            if let Some(rest) = line.strip_prefix("Exec=") {
                if profile.kind == 0 {
                    lines.push(format!("Exec={}", patch_premiere_exec(rest, &profile.ext_location)));
                    continue;
                }
            }
            if line.starts_with("Icon=") {
                icon_seen = true;
                lines.push(format!("Icon={icon}"));
                continue;
            }
        }
        lines.push(line.to_string());
    }
    if has_main && !icon_seen {
        if let Some(pos) = lines.iter().position(|l| l.trim() == "[Desktop Entry]") {
            lines.insert(pos + 1, format!("Icon={icon}"));
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(path, out).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(unix)]
pub fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o111);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
pub fn make_executable(_path: &Path) {}

pub fn mark_trusted(path: &Path) {
    let _ = command("gio")
        .args(["set", &path.to_string_lossy(), "metadata::trusted", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn fix_entries(profile: &Profile) -> Vec<String> {
    let home = PathBuf::from(home_dir());
    let apps_dir = home.join(".local/share/applications");
    let desktop_dir = run_capture("xdg-user-dir", &["DESKTOP"], None)
        .map(|s| expand_path(&s)).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join("Desktop"));
    let mut messages = Vec::new();
    let (apps_name, desktop_name) = if profile.kind == 0 {
        ("premierenux.desktop", "premierenux.desktop")
    } else {
        ("nuxfx-after-effects.desktop", "nuxfx-after-effects.desktop")
    };
    let apps_file = apps_dir.join(apps_name);
    let desktop_file = desktop_dir.join(desktop_name);

    if !apps_file.is_file() {
        messages.push(format!("[WARN] menu entry not found: {} (run INSTALL first)", apps_file.display()));
        return messages;
    }

    match patch_desktop_file(&apps_file, profile) {
        Ok(()) => messages.push(format!("[OK] fixed menu entry: {}", apps_file.display())),
        Err(e) => messages.push(format!("[ERROR] {}: {}", apps_file.display(), e)),
    }

    if !desktop_file.exists() {
        let _ = fs::create_dir_all(&desktop_dir);
        if fs::copy(&apps_file, &desktop_file).is_ok() {
            messages.push(format!("[OK] created desktop shortcut: {}", desktop_file.display()));
        }
    } else if let Err(e) = patch_desktop_file(&desktop_file, profile) {
        messages.push(format!("[ERROR] {}: {}", desktop_file.display(), e));
    } else {
        messages.push(format!("[OK] fixed desktop shortcut: {}", desktop_file.display()));
    }
    if desktop_file.exists() {
        make_executable(&desktop_file);
        mark_trusted(&desktop_file);
    }
    if apps_dir.is_dir() {
        let _ = command("update-desktop-database")
            .args(["-q", &apps_dir.to_string_lossy()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    messages
}


pub fn needs_ucrt(prefix: &Path) -> bool {
    let mut header = [0u8; 512];
    let path = prefix.join("drive_c/windows/system32/ucrtbase.dll");
    fs::File::open(path).and_then(|mut f| f.read_exact(&mut header)).is_err()
        || header.windows(16).any(|b| b == b"Wine builtin DLL")
}

pub fn shared_config(profile: &Profile) -> bool {
    read_config_values(profile).get("AEGNUX_SHARED").is_some_and(|v| v == "1")
}

pub fn shared_mode(profile: &Profile) -> bool {
    profile.kind == 1 && (shared_config(profile)
        || split_shell_words(&profile.install_options).iter().any(|s| s == "--shared"))
}

/// The options without one word; the rest stays as it was typed.
pub fn without_option(options: &str, word: &str) -> String {
    options.split(' ').filter(|w| *w != word).collect::<Vec<_>>().join(" ")
}

pub fn installer_options(profile: &Profile) -> Vec<String> {
    let mut args = split_shell_words(&profile.install_options);
    args.retain(|a| a != "--yes" && a != "-y");
    if args.is_empty() {
        args.push("--no-packages".into());
        if profile.kind == 0 { args.push("--cuda".into()); }
    }
    let source = expand_path(&profile.source);
    let has_source = args.iter().any(|a| matches!(a.as_str(), "--ae-dir" | "--ae-zip" | "--premiere-dir" | "--setup"));
    if !profile.source.trim().is_empty() && !has_source {
        let flag = if profile.kind == 0 {
            if source.file_name().is_some_and(|s| s.eq_ignore_ascii_case("Set-up.exe")) || is_zip(&source)
                || source.join("Set-up.exe").is_file() && !source.join("Adobe Premiere Pro.exe").is_file() { "--setup" }
            else { "--premiere-dir" }
        } else if is_zip(&source) {
            "--ae-zip"
        } else {
            "--ae-dir"
        };
        args.extend([flag.to_string(), source.to_string_lossy().into_owned()]);
    }
    if profile.kind == 1 && !profile.ext_location.trim().is_empty()
        && !args.iter().any(|s| s == "--plugins" || s == "--extensions")
    {
        args.extend(["--plugins".into(), expand_path(&profile.ext_location).to_string_lossy().into_owned()]);
    }
    args
}

pub fn install_args(profile: &Profile) -> String {
    let mut args = installer_options(profile);
    if !args.iter().any(|a| a == "--home" || a.starts_with("--home=")) {
        args.extend(["--home".into(), expand_path(&profile.home).to_string_lossy().into_owned()]);
    }
    format!("--yes {}", args.iter().map(|a| shq(a)).collect::<Vec<_>>().join(" "))
}

pub const SUITE: &str = "SET UP BOTH";

pub fn suite_command(profiles: &[Profile], share: bool) -> Result<String, String> {
    let [pr, ae] = profiles else { return Err("Both profiles are required.".into()) };
    let quote = |path: &Path| shq(&path.to_string_lossy());
    let prefix = |p: &Profile| effective_prefix(p, &read_config_values(p));
    let pp = quote(&prefix(pr));
    let shared = shared_mode(ae);
    if shared && shared_config(ae) && prefix(pr) != prefix(ae) {
        return Err("The saved NuxFX prefix differs from PremiereNux. Check both configurations.".into());
    }
    let fx = if shared { pp.clone() } else { quote(&prefix(ae)) };
    let mode = if shared { "shared" } else { "separate" };
    let pr_repo = quote(&expand_path(&pr.repo_path));
    let ae_repo = quote(&expand_path(&ae.repo_path));
    // Resolve aliases before starting either installer, including missing paths.
    let mut script = format!(r#"set -eu
pp=$(realpath -m -- {pp})
fx=$(realpath -m -- {fx})
if [[ {mode} == separate && ( "$pp" == "$fx" || {pp} -ef {fx} ) ]]; then
    echo 'Enable --shared to use the PremiereNux prefix.' >&2
    exit 2
fi
unset WINEPREFIX WINE_BIN_DIR PP_DIR AE_DIR DZN_PREFIX PRNUX_CONFIG AEGNUX_CONFIG PRNUX_HOME AEGNUX_HOME
"#);
    for p in profiles {
        let repo = quote(&expand_path(&p.repo_path));
        let url = shq(p.repo_url.trim());
        if p.repo_path.trim().is_empty() || p.home.trim().is_empty() {
            return Err("Set a repository and an install folder for both profiles.".into());
        }
        script.push_str(&format!(r#"if [[ ! -e {repo} ]]; then mkdir -p -- "$(dirname -- {repo})"; git clone -- {url} {repo}; fi
[[ -f {repo}/install.sh ]] || {{ echo "Missing install.sh in" {repo} >&2; exit 2; }}
"#));
    }
    script.push_str(&format!(r#"[[ -f {ae_repo}/scripts/nuxlink.py && -d {pr_repo}/nuxlink/panel ]] || {{ echo 'Update both repositories for NuxLink.' >&2; exit 2; }}
"#));
    for p in profiles {
        let cfg = read_config_values(p);
        let home = effective_home(p, &cfg);
        let options = installer_options(p);
        if options.iter().any(|a| a == "--home" || a.starts_with("--home=")) {
            return Err("Use the install folder field for --home when pairing.".into());
        }
        let args = options.iter().map(|a| shq(a)).collect::<Vec<_>>().join(" ");
        let repo = quote(&expand_path(&p.repo_path));
        let config = quote(&expand_path(&p.config_path));
        let key = if p.kind == 0 { "PRNUX" } else { "AEGNUX" };
        script.push_str(&format!("export {key}_CONFIG={config}\n(\ncd {repo}\n"));
        for (name, value) in profile_env(p) {
            script.push_str(&format!("export {name}={}\n", shq(&value)));
        }
        if p.kind == 1 && shared {
            let cfg = read_config_values(pr);
            let runner = effective_runner(pr, &cfg, &effective_home(pr, &cfg));
            script.push_str(&format!("export WINEPREFIX=\"$pp\" WINE_BIN_DIR={}\n", quote(&runner)));
        }
        let ready = if p.kind == 0 {
            r#"[[ -f "${PP_DIR:-}/Adobe Premiere Pro.exe" ]] || compgen -G "$WINEPREFIX/drive_c/Program Files/Adobe/Adobe Premiere Pro 20*/Adobe Premiere Pro.exe" >/dev/null"#
        } else if shared {
            r#"[[ -f "$AE_DIR/AfterFX.exe" && -f "$WINEPREFIX/.nuxfx-shared" ]]"#
        } else {
            r#"[[ -f "$AE_DIR/AfterFX.exe" ]]"#
        };
        script.push_str(&format!(r#"if [[ -f "$WINEPREFIX/system.reg" && -x "$WINE_BIN_DIR/wine" ]] && ( {ready} ); then
    echo "{key} already installed"
else
    bash install.sh --yes --home {} {args}
fi
)
"#, quote(&home)));
    }
    let plugin_args = if share && !shared { " --plugins both" } else { "" };
    let cfg = read_config_values(ae);
    let app = config_path_value(&cfg, "AE_DIR", effective_home(ae, &cfg).join("AE"));
    script.push_str(&format!(
        "PRNUX_PREFIX=\"$pp\" AEGNUX_PREFIX=\"$fx\" AE_DIR={} python3 -IB {ae_repo}/scripts/nuxlink.py --premiere-repo {pr_repo}{plugin_args}\n",
        quote(&app)
    ));
    Ok(script)
}

pub fn install_command(profile: &Profile) -> String {
    let repo = expand_path(&profile.repo_path);
    format!(
        "cd {} && bash install.sh {}",
        shq(&repo.to_string_lossy()),
        install_args(profile)
    )
}

/// Whether After Effects is installed in the same Wine as Premiere Pro, and so goes with it.
pub fn in_one_prefix(profiles: &[Profile]) -> bool {
    let [pr, ae] = profiles else { return false };
    let prefix = |p: &Profile| fs::canonicalize(effective_prefix(p, &read_config_values(p))).ok();
    shared_config(ae) || prefix(pr).is_some_and(|dir| prefix(ae) == Some(dir))
}

/// Both projects bring a script that removes what their installer made. With one
/// Wine for both, After Effects comes out first: Premiere Pro's script refuses otherwise.
pub fn uninstall_command(profiles: &[Profile], kind: usize, ae_installed: bool) -> Result<String, String> {
    let mut script = String::from("set -e\n");
    let order: &[usize] = if kind == 0 && ae_installed && in_one_prefix(profiles) { &[1, 0] } else { &[kind] };
    for &k in order {
        let p = profiles.iter().find(|p| p.kind == k).ok_or("Both profiles are required.")?;
        let tool = expand_path(&p.repo_path).join("scripts/uninstall.sh");
        if !tool.is_file() { return Err(format!("Update {} first. Its copy here cannot uninstall yet.", ["PremiereNux", "NuxFX"][k])) }
        // The job carries the variables of one editor only.
        let configs = profiles.iter().map(|p| (["PRNUX_CONFIG", "AEGNUX_CONFIG"][p.kind].to_owned(), expand_path(&p.config_path).to_string_lossy().into_owned()));
        let vars: String = profile_env(p).into_iter().chain(configs).map(|(key, value)| format!(" {key}={}", shq(&value))).collect();
        script.push_str(&format!("env -u PRNUX_HOME -u AEGNUX_HOME -u WINEPREFIX -u WINE_BIN_DIR -u PP_DIR -u AE_DIR -u DZN_PREFIX{vars} bash {} --yes\n",
            shq(&tool.to_string_lossy())));
    }
    Ok(script)
}

pub fn update_command(profile: &Profile) -> String {
    let repo = expand_path(&profile.repo_path);
    let repo_s = shq(&repo.to_string_lossy());
    format!(
        "set -e; cd {repo}; echo \"Checking for updates...\"; git fetch origin; echo; echo \"Incoming commits:\"; commits=$(git --no-pager log --oneline --decorate HEAD..@{{upstream}} 2>/dev/null || true); if [ -n \"$commits\" ]; then echo \"$commits\"; else echo \"  (no new commits listed; fast-forwarding anyway)\"; fi; echo; echo \"Pulling...\"; git pull --ff-only; echo; echo \"Running installer...\"; bash install.sh {args}",
        repo = repo_s,
        args = install_args(profile)
    )
}

pub fn list_disks() -> Vec<Disk> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let home = home_dir();
    let mut out: Vec<Disk> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in mounts.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let mp = parts[1]
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\");
        let fstype = parts[2];
        let opts = parts[3];
        if !matches!(
            fstype,
            "ext4" | "ext3" | "ext2" | "btrfs" | "xfs" | "f2fs" | "jfs" | "zfs" | "vfat" | "exfat" | "ntfs" | "ntfs3" | "fuseblk" | "hfsplus" | "apfs"
        ) {
            continue;
        }
        if opts.split(',').any(|o| o == "ro") {
            continue;
        }
        let is_system = mp == "/"
            || mp == home
            || mp == "/home"
            || ["/boot", "/var", "/usr", "/opt", "/etc", "/tmp", "/dev", "/proc", "/sys", "/snap"]
                .iter()
                .any(|p| mp == *p || mp.starts_with(&format!("{p}/")))
            || (mp.starts_with("/run/") && !mp.starts_with("/run/media/"));
        if is_system {
            continue;
        }
        if !seen.insert(mp.clone()) {
            continue;
        }
        let writable = command("test")
            .args(["-w", &mp])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !writable {
            continue;
        }
        let avail = run_capture("df", &["-h", "--output=avail", &mp], None)
            .and_then(|s| s.lines().last().map(|l| l.trim().to_string()))
            .unwrap_or_default();
        let label = if avail.is_empty() {
            fstype.to_string()
        } else {
            format!("{avail} free · {fstype}")
        };
        out.push(Disk {
            path: mp.into(),
            label: label.into(),
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

pub fn prefix_user(prefix: &Path) -> Option<String> {
    let users_dir = prefix.join("drive_c/users");
    let mut candidates: Vec<String> = fs::read_dir(users_dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "Public" || !entry.path().is_dir() {
                None
            } else {
                Some(name)
            }
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let linux_user = std::env::var("USER").unwrap_or_default();
    if candidates.iter().any(|c| c == &linux_user) {
        return Some(linux_user);
    }
    candidates.sort();
    candidates.into_iter().next()
}

pub fn read_sorted_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || name == "dummy.txt" {
                        None
                    } else {
                        Some((name, entry.path()))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn xml_attr(text: &str, name: &str) -> Option<String> {
    let mut start = 0;
    while let Some(pos) = text[start..].find(name) {
        let idx = start + pos;
        let after = idx + name.len();
        let rest = text[after..].trim_start();
        if let Some(rest) = rest.strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                if let Some(end) = rest.find('"') {
                    return Some(rest[..end].to_string());
                }
            }
            return None;
        }
        start = after;
    }
    None
}

pub fn xml_menu_text(text: &str) -> Option<String> {
    let start = text.find("<Menu>")? + "<Menu>".len();
    let rest = &text[start..];
    let end = rest.find("</Menu>")?;
    let value = rest[..end].trim();
    if value.is_empty() || value.contains('<') || value.contains('%') || value.contains('&') {
        None
    } else {
        Some(value.to_string())
    }
}

pub fn json_string_field(text: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let mut start = 0;
    while let Some(pos) = text[start..].find(&needle) {
        let idx = start + pos + needle.len();
        let rest = text[idx..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                let mut out = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => return Some(out),
                        '\\' => {
                            if let Some(n) = chars.next() {
                                out.push(match n {
                                    'n' => '\n',
                                    't' => '\t',
                                    'r' => '\r',
                                    '"' => '"',
                                    '\\' => '\\',
                                    '/' => '/',
                                    other => other,
                                });
                            }
                        }
                        _ => out.push(c),
                    }
                }
                return Some(out);
            }
        }
        start = idx;
    }
    None
}

pub fn reg_string_value(line: &str, key: &str) -> Option<String> {
    let prefix = format!("\"{key}\"=");
    let rest = line.trim().strip_prefix(&prefix)?;
    let rest = rest.strip_prefix("str(2):").unwrap_or(rest).trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(match n {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        '"' => '"',
                        '\\' => '\\',
                        other => other,
                    });
                }
            }
            _ => out.push(c),
        }
    }
    None
}

#[derive(Clone)]
pub struct UninstallEntry {
    name: String,
    publisher: String,
    version: String,
    install_location: String,
    uninstall_string: String,
    quiet_uninstall: String,
    display_icon: String,
}

pub fn parse_uninstall_entries(prefix: &Path) -> Vec<UninstallEntry> {
    let mut out = Vec::new();
    for reg in ["system.reg", "user.reg"] {
        let Ok(text) = fs::read_to_string(prefix.join(reg)) else { continue };
        let mut current: Option<UninstallEntry> = None;
        let mut in_uninstall = false;
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            if line.starts_with('[') {
                if let Some(entry) = current.take() {
                    if !entry.name.is_empty() {
                        out.push(entry);
                    }
                }
                let key = line[1..].split(']').next().unwrap_or("").replace("\\\\", "\\");
                in_uninstall = key.starts_with(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\")
                    || key.starts_with(r"Software\Wow6432Node\Microsoft\Windows\CurrentVersion\Uninstall\");
                if in_uninstall {
                    current = Some(UninstallEntry {
                        name: String::new(),
                        publisher: String::new(),
                        version: String::new(),
                        install_location: String::new(),
                        uninstall_string: String::new(),
                        quiet_uninstall: String::new(),
                        display_icon: String::new(),
                    });
                }
                continue;
            }
            if !in_uninstall {
                continue;
            }
            if let Some(entry) = current.as_mut() {
                if let Some(v) = reg_string_value(line, "DisplayName") {
                    entry.name = v;
                } else if let Some(v) = reg_string_value(line, "Publisher") {
                    entry.publisher = v;
                } else if let Some(v) = reg_string_value(line, "DisplayVersion") {
                    entry.version = v;
                } else if let Some(v) = reg_string_value(line, "InstallLocation") {
                    entry.install_location = v;
                } else if let Some(v) = reg_string_value(line, "UninstallString") {
                    entry.uninstall_string = v;
                } else if let Some(v) = reg_string_value(line, "QuietUninstallString") {
                    entry.quiet_uninstall = v;
                } else if let Some(v) = reg_string_value(line, "DisplayIcon") {
                    entry.display_icon = v;
                }
            }
        }
        if let Some(entry) = current {
            if !entry.name.is_empty() {
                out.push(entry);
            }
        }
    }
    out
}

pub fn split_command_line(raw: &str) -> (String, String) {
    let t = raw.trim();
    if t.is_empty() {
        return (String::new(), String::new());
    }
    if let Some(rest) = t.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    match t.find(|c: char| c.is_whitespace()) {
        Some(idx) => (t[..idx].to_string(), t[idx..].trim().to_string()),
        None => (t.to_string(), String::new()),
    }
}

pub fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    let low = name.to_lowercase();
    for entry in fs::read_dir(dir).ok()?.filter_map(|e| e.ok()) {
        if entry.file_name().to_string_lossy().to_lowercase() == low {
            return Some(entry.path());
        }
    }
    None
}

pub fn resolve_rel_ci(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for part in rel.split('/').filter(|p| !p.is_empty() && *p != ".") {
        cur = child_ci(&cur, part)?;
    }
    Some(cur)
}

pub fn resolve_win_path(prefix: &Path, ext: Option<&Path>, raw: &str, want_dir: bool) -> Option<PathBuf> {
    let cleaned = raw.trim().trim_matches('"');
    if cleaned.is_empty() {
        return None;
    }
    let cleaned = if want_dir {
        cleaned
    } else {
        cleaned.split(',').next().unwrap_or(cleaned).trim()
    };
    let normalized = cleaned.replace('\\', "/");
    let check = |p: PathBuf| -> Option<PathBuf> {
        if want_dir {
            if p.is_dir() { Some(p) } else { None }
        } else if p.is_file() {
            Some(p)
        } else {
            None
        }
    };
    let low = normalized.to_lowercase();
    if let Some(rest) = normalized.strip_prefix("C:/").or_else(|| normalized.strip_prefix("c:/")) {
        if let Some(p) = resolve_rel_ci(&prefix.join("drive_c"), rest) {
            if let Some(p) = check(p) {
                return Some(p);
            }
        }
        if let Some(ext) = ext {
            if let Some(p) = resolve_rel_ci(ext, rest) {
                if let Some(p) = check(p) {
                    return Some(p);
                }
            }
        }
        return None;
    }
    if let Some(rest) = normalized.strip_prefix("Z:/").or_else(|| normalized.strip_prefix("z:/")) {
        return check(PathBuf::from("/").join(rest));
    }
    if normalized.starts_with('/') {
        return check(PathBuf::from(&normalized));
    }
    if low.contains(':') {
        return None;
    }
    if let Some(p) = resolve_rel_ci(&prefix.join("drive_c"), &normalized) {
        if let Some(p) = check(p) {
            return Some(p);
        }
    }
    if let Some(ext) = ext {
        if let Some(p) = resolve_rel_ci(ext, &normalized) {
            if let Some(p) = check(p) {
                return Some(p);
            }
        }
    }
    None
}

pub fn json_objects_in_array(text: &str, field: &str) -> Vec<String> {
    let needle = format!("\"{field}\"");
    let Some(pos) = text.find(&needle) else { return Vec::new() };
    let rest = &text[pos + needle.len()..];
    let Some(open) = rest.find('[') else { return Vec::new() };
    let body = &rest[open + 1..];
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for (i, ch) in body.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    out.push(body[start..=i].to_string());
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

pub fn app_badge(name: &str) -> String {
    let mut chars: Vec<char> = Vec::new();
    for word in name.split_whitespace() {
        let w = word.trim_matches(|c: char| !c.is_alphanumeric());
        if w.is_empty() {
            continue;
        }
        let low = w.to_lowercase();
        if ["install", "the", "for", "and", "of"].contains(&low.as_str()) {
            continue;
        }
        if let Some(c) = w.chars().next() {
            chars.push(c.to_ascii_uppercase());
            if chars.len() == 2 {
                break;
            }
        }
    }
    if chars.len() < 2 {
        chars.clear();
        let mut it = name.chars().filter(|c| c.is_alphanumeric());
        if let Some(c) = it.next() {
            chars.push(c.to_ascii_uppercase());
        }
        if let Some(c) = it.next() {
            chars.push(c.to_ascii_uppercase());
        }
    }
    if chars.is_empty() {
        "?".into()
    } else {
        chars.into_iter().collect()
    }
}

pub fn app_key(name: &str) -> String {
    let l = name.to_lowercase();
    if l.contains("mister horse") || l.contains("product manager") || l.contains("productmanager") {
        "misterhorse".into()
    } else if l.contains("sapphire") {
        "sapphire".into()
    } else {
        l.chars().filter(|c| c.is_alphanumeric()).collect()
    }
}

pub fn push_app(apps: &mut Vec<PluginApp>, entry: PluginApp) {
    let key = app_key(&entry.name);
    if let Some(existing) = apps.iter_mut().find(|a| app_key(&a.name) == key) {
        if existing.uninstall.is_empty() && !entry.uninstall.is_empty() {
            existing.uninstall = entry.uninstall;
            existing.uninstall_args = entry.uninstall_args;
        } else if existing.uninstall_args.is_empty() && !entry.uninstall_args.is_empty() {
            existing.uninstall_args = entry.uninstall_args;
        }
        if existing.folder.is_empty() || existing.folder.to_lowercase().contains("system32") {
            if !entry.folder.is_empty() && !entry.folder.to_lowercase().contains("system32") {
                existing.folder = entry.folder;
            }
        }
        if existing.exe.is_empty() && !entry.exe.is_empty() {
            existing.exe = entry.exe;
        }
        return;
    }
    apps.push(entry);
}

pub fn app_detail(prefix: &Path, ext: Option<&Path>, path: &Path) -> String {
    if let Some(ext) = ext {
        if path.starts_with(ext) {
            return "Windows program · ext-location".into();
        }
    }
    if path.starts_with(prefix) {
        "Windows program".into()
    } else {
        "Windows program · external folder".into()
    }
}

pub fn is_ignored_program(name: &str, publisher: &str) -> bool {
    let combined = format!("{} {}", name, publisher).to_lowercase();
    [
        "adobe", "microsoft", "wine", "redistributable", "visual c++", "vcredist",
        "winetricks", "mono", "gecko", "directx", "vulkan", "dxvk", "update for",
        "security update", "hotfix", "windows driver", "nvidia",
    ]
    .iter()
    .any(|bad| combined.contains(bad))
}

pub fn find_uninstall_entry<'a>(
    entries: &'a [UninstallEntry],
    name: &str,
    folder: &Path,
) -> Option<&'a UninstallEntry> {
    let folder_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let low = name.to_lowercase();
    entries.iter().find(|e| {
        let n = e.name.to_lowercase();
        if low.contains("sapphire") || folder_name.contains("sapphire") {
            return n.contains("sapphire") || n.contains("boris fx");
        }
        if low.contains("mister horse")
            || low.contains("product manager")
            || folder_name.contains("product manager")
            || folder_name.contains("mister horse")
        {
            return n.contains("mister horse") || n.contains("product manager");
        }
        if n.is_empty() {
            return false;
        }
        n == low || n.contains(&low) || low.contains(&n)
    })
}

pub fn uninstall_from_entry(
    entry: &UninstallEntry,
    prefix: &Path,
    ext: Option<&Path>,
) -> Option<(String, String)> {
    for raw in [&entry.uninstall_string, &entry.quiet_uninstall] {
        if raw.trim().is_empty() {
            continue;
        }
        let (prog, mut args) = split_command_line(raw);
        let low = prog.to_lowercase();
        if low.ends_with("msiexec.exe") || low == "msiexec" {
            if let Some(sys) = resolve_rel_ci(&prefix.join("drive_c"), "windows/system32/msiexec.exe") {
                if sys.is_file() {
                    if args.to_lowercase().starts_with("/i") {
                        args = format!("/X{}", &args[2..]);
                    }
                    return Some((sys.to_string_lossy().to_string(), args));
                }
            }
        }
        if let Some(p) = resolve_win_path(prefix, ext, &prog, false) {
            return Some((p.to_string_lossy().to_string(), args));
        }
        if !entry.display_icon.trim().is_empty() {
            if let Some(p) = resolve_win_path(prefix, ext, &entry.display_icon, false) {
                if p.file_name().map(|n| n.to_string_lossy().to_lowercase().ends_with(".exe")).unwrap_or(false) {
                    return Some((p.to_string_lossy().to_string(), String::new()));
                }
            }
        }
    }
    None
}

pub fn find_uninstaller_cmd(
    entries: &[UninstallEntry],
    prefix: &Path,
    ext: Option<&Path>,
    name: &str,
    folder: &Path,
) -> (String, String) {
    if let Some(entry) = find_uninstall_entry(entries, name, folder) {
        if let Some((exe, args)) = uninstall_from_entry(entry, prefix, ext) {
            return (exe, args);
        }
    }
    for fname in ["unins000.exe", "unins001.exe", "uninstall.exe"] {
        let p = folder.join(fname);
        if p.is_file() {
            return (p.to_string_lossy().to_string(), String::new());
        }
    }
    (String::new(), String::new())
}

pub fn product_manager_exe(prefix: &Path, ext: Option<&Path>) -> Option<(PathBuf, bool)> {
    let mut roots = vec![(prefix.join("drive_c"), false)];
    if let Some(ext) = ext {
        roots.push((ext.to_path_buf(), true));
    }
    for (base, is_ext) in roots {
        for rel in [
            "Program Files/Mister Horse Product Manager/ProductManager.exe",
            "Program Files (x86)/Mister Horse Product Manager/ProductManager.exe",
            "Mister Horse Product Manager/ProductManager.exe",
            "Programs/Mister Horse Product Manager/ProductManager.exe",
        ] {
            if let Some(p) = resolve_rel_ci(&base, rel) {
                if p.is_file() {
                    return Some((p, is_ext));
                }
            }
        }
    }
    None
}

pub fn sapphire_exe_in(dir: &Path) -> Option<PathBuf> {
    for rel in [
        "preset-browser/preset-browser.exe",
        "bfx-license-tool/bfx-license-tool.exe",
        "configuration-editor/configuration-editor.exe",
    ] {
        if let Some(p) = resolve_rel_ci(dir, rel) {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn collect_sapphire_folders(base: &Path, is_ext: bool, out: &mut Vec<(PathBuf, bool)>) {
    if base
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase().contains("sapphire"))
        .unwrap_or(false)
    {
        out.push((base.to_path_buf(), is_ext));
    }
    let mut parents = Vec::new();
    for rel in ["BorisFX", "Program Files/BorisFX", "Program Files (x86)/BorisFX"] {
        if let Some(p) = resolve_rel_ci(base, rel) {
            if p.is_dir() {
                parents.push(p);
            }
        }
    }
    for parent in parents {
        for (name, path) in read_sorted_entries(&parent) {
            if path.is_dir() && name.to_lowercase().contains("sapphire") {
                out.push((path, is_ext));
            }
        }
    }
}

pub fn sapphire_display_name(folder: &Path) -> String {
    let raw = folder
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Sapphire".into());
    let mut name = raw.trim().to_string();
    if name.to_lowercase().ends_with(" adobe") {
        name = name[..name.len() - 6].trim().to_string();
    }
    if name.to_lowercase().starts_with("sapphire") {
        format!("Boris FX {name}")
    } else if name.to_lowercase().contains("sapphire") {
        name
    } else {
        "Boris FX Sapphire".into()
    }
}

pub fn collect_plugin_apps(prefix: &Path, profile: &Profile) -> Vec<PluginApp> {
    let ext_raw = profile.ext_location.trim();
    let ext_path = if ext_raw.is_empty() {
        None
    } else {
        let p = expand_path(ext_raw);
        if p.is_dir() { Some(p) } else { None }
    };
    let ext = ext_path.as_deref();
    let entries = parse_uninstall_entries(prefix);
    let mut apps: Vec<PluginApp> = Vec::new();

    if let Ok(text) = fs::read_to_string(prefix.join("neutron-programs.json")) {
        for obj in json_objects_in_array(&text, "programs") {
            let name = json_string_field(&obj, "name").unwrap_or_default();
            let exe_raw = json_string_field(&obj, "exe").unwrap_or_default();
            if name.trim().is_empty() || exe_raw.trim().is_empty() {
                continue;
            }
            let args = json_string_field(&obj, "args").unwrap_or_default();
            let Some(exe) = resolve_win_path(prefix, ext, &exe_raw, false) else { continue };
            let folder = exe
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| prefix.to_path_buf());
            let (uninstall, uninstall_args) = find_uninstaller_cmd(&entries, prefix, ext, &name, &folder);
            let detail = app_detail(prefix, ext, &exe);
            push_app(&mut apps, PluginApp {
                name: name.trim().into(),
                detail: detail.into(),
                badge: app_badge(&name).into(),
                exe: exe.to_string_lossy().to_string(),
                args: args.into(),
                folder: folder.to_string_lossy().to_string(),
                uninstall: uninstall.into(),
                uninstall_args: uninstall_args.into(),
            });
        }
    }

    for entry in &entries {
        if entry.name.trim().is_empty() || is_ignored_program(&entry.name, &entry.publisher) {
            continue;
        }
        let low = entry.name.to_lowercase();
        if low.contains("mister horse") || low.contains("product manager") {
            if let Some((exe, is_ext)) = product_manager_exe(prefix, ext) {
                let folder = exe
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| prefix.to_path_buf());
                let name = "Mister Horse Product Manager".to_string();
                let (uninstall, uninstall_args) = uninstall_from_entry(entry, prefix, ext)
                    .unwrap_or_else(|| find_uninstaller_cmd(&entries, prefix, ext, &name, &folder));
                let detail = if is_ext {
                    "Windows program · ext-location".to_string()
                } else {
                    app_detail(prefix, ext, &exe)
                };
                push_app(&mut apps, PluginApp {
                    name: name.as_str().into(),
                    detail: detail.into(),
                    badge: app_badge(&name).into(),
                    exe: exe.to_string_lossy().to_string(),
                    args: "".into(),
                    folder: folder.to_string_lossy().to_string(),
                    uninstall: uninstall.into(),
                    uninstall_args: uninstall_args.into(),
                });
            }
            continue;
        }
        if low.contains("sapphire") || low.contains("boris fx") {
            let mut found: Vec<(PathBuf, bool)> = Vec::new();
            if let Some(dir) = resolve_win_path(prefix, ext, &entry.install_location, true) {
                let is_ext = ext.map(|e| dir.starts_with(e)).unwrap_or(false);
                found.push((dir, is_ext));
            }
            collect_sapphire_folders(&prefix.join("drive_c"), false, &mut found);
            if let Some(ext) = ext {
                collect_sapphire_folders(ext, true, &mut found);
            }
            for (dir, is_ext) in found {
                let Some(exe) = sapphire_exe_in(&dir) else { continue };
                let name = sapphire_display_name(&dir);
                let (uninstall, uninstall_args) = uninstall_from_entry(entry, prefix, ext)
                    .unwrap_or_else(|| find_uninstaller_cmd(&entries, prefix, ext, &name, &dir));
                let detail = if is_ext {
                    "Windows program · ext-location".to_string()
                } else {
                    app_detail(prefix, ext, &exe)
                };
                push_app(&mut apps, PluginApp {
                    name: name.as_str().into(),
                    detail: detail.into(),
                    badge: app_badge(&name).into(),
                    exe: exe.to_string_lossy().to_string(),
                    args: "".into(),
                    folder: dir.to_string_lossy().to_string(),
                    uninstall: uninstall.into(),
                    uninstall_args: uninstall_args.into(),
                });
            }
        }
    }

    if let Some((exe, is_ext)) = product_manager_exe(prefix, ext) {
        let folder = exe
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| prefix.to_path_buf());
        let name = "Mister Horse Product Manager".to_string();
        let (uninstall, uninstall_args) = find_uninstaller_cmd(&entries, prefix, ext, &name, &folder);
        let detail = if is_ext {
            "Windows program · ext-location".to_string()
        } else {
            app_detail(prefix, ext, &exe)
        };
        push_app(&mut apps, PluginApp {
            name: name.as_str().into(),
            detail: detail.into(),
            badge: app_badge(&name).into(),
            exe: exe.to_string_lossy().to_string(),
            args: "".into(),
            folder: folder.to_string_lossy().to_string(),
            uninstall: uninstall.into(),
            uninstall_args: uninstall_args.into(),
        });
    }

    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    collect_sapphire_folders(&prefix.join("drive_c"), false, &mut found);
    if let Some(ext) = ext {
        collect_sapphire_folders(ext, true, &mut found);
    }
    let mut seen_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (dir, is_ext) in found {
        if !seen_dirs.insert(dir.to_string_lossy().to_lowercase()) {
            continue;
        }
        let Some(exe) = sapphire_exe_in(&dir) else { continue };
        let name = sapphire_display_name(&dir);
        let (uninstall, uninstall_args) = find_uninstaller_cmd(&entries, prefix, ext, &name, &dir);
        let detail = if is_ext {
            "Windows program · ext-location".to_string()
        } else {
            app_detail(prefix, ext, &exe)
        };
        push_app(&mut apps, PluginApp {
            name: name.as_str().into(),
            detail: detail.into(),
            badge: app_badge(&name).into(),
            exe: exe.to_string_lossy().to_string(),
            args: "".into(),
            folder: dir.to_string_lossy().to_string(),
            uninstall: uninstall.into(),
            uninstall_args: uninstall_args.into(),
        });
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub struct PluginInventory {
    pub apps: Vec<PluginApp>,
    pub extensions: Vec<PluginEntry>,
    pub uxp: Vec<PluginEntry>,
    pub shared: Vec<PluginEntry>,
    pub vst3: Vec<PluginEntry>,
    pub folders: Vec<PluginFolder>,
}

pub fn count_effects(path: &Path) -> usize {
    if path.is_symlink() { return 0; }
    if path.is_file() {
        return usize::from(path.extension().is_some_and(|s| s.eq_ignore_ascii_case("aex")));
    }
    read_sorted_entries(path).iter().map(|(_, child)| count_effects(child)).sum()
}

pub fn collect_plugin_inventory(prefix: &Path, profile: &Profile) -> PluginInventory {
    let drive = prefix.join("drive_c");
    let user = prefix_user(prefix);
    let mut extensions = Vec::new();
    let mut cep_roots = vec![drive.join("Program Files (x86)/Common Files/Adobe/CEP/extensions")];
    if let Some(u) = &user {
        cep_roots.push(drive.join(format!("users/{u}/AppData/Roaming/Adobe/CEP/extensions")));
    }
    let mut seen_ext: std::collections::HashSet<String> = std::collections::HashSet::new();
    for root in &cep_roots {
        for (ext_id, dir) in read_sorted_entries(root) {
            let manifest = dir.join("CSXS/manifest.xml");
            if !manifest.is_file() || ext_id.starts_with("com.adobe.") {
                continue;
            }
            if !seen_ext.insert(ext_id.clone()) {
                continue;
            }
            let text = fs::read_to_string(&manifest).unwrap_or_default();
            let name = xml_attr(&text, "ExtensionBundleName")
                .filter(|v| !v.trim().is_empty() && !v.contains('%'))
                .or_else(|| xml_menu_text(&text))
                .unwrap_or_else(|| ext_id.clone());
            let version = xml_attr(&text, "ExtensionBundleVersion").unwrap_or_default();
            extensions.push(PluginEntry {
                name: name.into(),
                detail: version.into(),
                item: removable(&ext_id, &dir),
            });
        }
    }

    let mut uxp = Vec::new();
    let mut uxp_roots = Vec::new();
    if let Some(u) = &user {
        uxp_roots.push(drive.join(format!("users/{u}/AppData/Roaming/Adobe/UXP/Plugins/External")));
    }
    uxp_roots.push(drive.join("Program Files/Common Files/Adobe/UXP/Plugins/External"));
    let mut seen_uxp: std::collections::HashSet<String> = std::collections::HashSet::new();
    for root in &uxp_roots {
        for (folder, dir) in read_sorted_entries(root) {
            if !dir.is_dir() {
                continue;
            }
            let manifest = dir.join("manifest.json");
            let Ok(text) = fs::read_to_string(&manifest) else { continue };
            let id = json_string_field(&text, "id").unwrap_or_default();
            let name = json_string_field(&text, "name")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| if id.is_empty() { folder.clone() } else { id.clone() });
            let version = json_string_field(&text, "version").unwrap_or_default();
            let key = format!("{}|{}", id, folder);
            if !seen_uxp.insert(key) {
                continue;
            }
            uxp.push(PluginEntry {
                name: name.into(),
                detail: version.into(),
                // The tool of After Effects knows neither UXP nor VST3.
                item: if profile.kind == 0 { removable(&folder, &dir) } else { String::new() },
            });
        }
    }

    let shared_dir = drive.join("Program Files/Adobe/Common/Plug-ins/7.0/MediaCore");
    let vst3_dir = drive.join("Program Files/Common Files/VST3");
    let shared: Vec<PluginEntry> = read_sorted_entries(&shared_dir)
        .into_iter()
        .map(|(name, path)| {
            let count = count_effects(&path);
            PluginEntry {
                item: removable(&name, &path),
                name: name.into(),
                detail: if count > 0 { format!("{count} .aex").into() } else { "".into() },
            }
        })
        .collect();
    let vst3: Vec<PluginEntry> = read_sorted_entries(&vst3_dir)
        .into_iter()
        .map(|(name, path)| PluginEntry {
            item: if profile.kind == 0 { removable(&name, &path) } else { String::new() },
            name: name.into(),
            detail: "".into(),
        })
        .collect();

    let uxp_folder = if let Some(u) = &user {
        drive.join(format!("users/{u}/AppData/Roaming/Adobe/UXP/Plugins/External"))
    } else {
        drive.join("Program Files/Common Files/Adobe/UXP/Plugins/External")
    };
    let cep_dir = drive.join("Program Files (x86)/Common Files/Adobe/CEP/extensions");
    let mut folders = vec![
        PluginFolder {
            label: "After Effects, Premiere Pro and Media Encoder plugins".into(),
            path: shared_dir.to_string_lossy().to_string(),
        },
        PluginFolder {
            label: "Extension panels".into(),
            path: cep_dir.to_string_lossy().to_string(),
        },
        PluginFolder {
            label: "UXP plugins".into(),
            path: uxp_folder.to_string_lossy().to_string(),
        },
        PluginFolder {
            label: "VST3 audio plugins".into(),
            path: vst3_dir.to_string_lossy().to_string(),
        },
    ];
    let adobe = drive.join("Program Files/Adobe");
    let mut ae_roots: Vec<(String, PathBuf)> = read_sorted_entries(&adobe)
        .into_iter()
        .filter(|(name, dir)| name.starts_with("Adobe After Effects") && dir.is_dir())
        .collect();
    ae_roots.sort_by(|a, b| b.0.cmp(&a.0));
    if profile.kind == 1 {
        let cfg = read_config_values(profile);
        let path = config_path_value(&cfg, "AE_DIR", effective_home(profile, &cfg).join("AE"));
        if path.join("AfterFX.exe").is_file() { ae_roots.insert(0, ("NuxFX".into(), path)); }
    }
    if let Some((_, root)) = ae_roots.into_iter().next() {
        let base = if root.join("Support Files").is_dir() {
            root.join("Support Files")
        } else {
            root
        };
        if base.join("Plug-ins").is_dir() {
            folders.push(PluginFolder {
                label: "After Effects only plugins".into(),
                path: base.join("Plug-ins").to_string_lossy().to_string(),
            });
        }
        let scripts = base.join("Scripts/ScriptUI Panels");
        if scripts.is_dir() {
            if profile.kind == 1 {
                for (name, path) in read_sorted_entries(&scripts) {
                    if matches!(path.extension().and_then(|s| s.to_str()), Some("jsx" | "jsxbin")) {
                        extensions.push(PluginEntry { item: removable(&name, &path), name, detail: "ScriptUI".into() });
                    }
                }
                for (name, path) in read_sorted_entries(&base.join("Presets/NuxFX")) {
                    extensions.push(PluginEntry { item: removable(&name, &path), name, detail: "Preset".into() });
                }
            }
            folders.push(PluginFolder {
                label: "After Effects scripts (ScriptUI panels)".into(),
                path: scripts.to_string_lossy().to_string(),
            });
        }
    }

    let app_profile = if profile.ext_location.trim().is_empty() {
        let mut p = profile.clone();
        let settings = load_settings();
        if let Some(v) = settings.get("premiere.ext") {
            if !v.trim().is_empty() {
                p.ext_location = v.clone();
            }
        }
        p
    } else {
        profile.clone()
    };
    PluginInventory {
        apps: collect_plugin_apps(prefix, &app_profile),
        extensions,
        uxp,
        shared,
        vst3,
        folders,
    }
}

/// The name for the plug-in tool. Links belong to NuxLink or a linked folder, and two panels to After Effects.
fn removable(name: &str, path: &Path) -> String {
    const ADOBE: [&str; 2] = ["Create Nulls From Paths.jsx", "VR Comp Editor.jsx"];
    if path.is_symlink() || ADOBE.contains(&name) { String::new() } else { name.to_string() }
}

/// Pulls `owner` and `repo` out of a GitHub link. Accepts the plain page URL,
/// a `.git` clone URL, and extra path after the repo.
pub fn github_owner_repo(url: &str) -> Option<(String, String)> {
    let s = url.trim().trim_start_matches("git+");
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    // git@github.com:owner/repo(.git)
    let rest = s.strip_prefix("github.com/").or_else(|| s.strip_prefix("github.com:"))?;
    let mut parts = rest.split(['/', '?', '#']).filter(|p| !p.is_empty());
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.trim_end_matches(".git").to_string();
    if owner.is_empty() || repo.is_empty() { return None; }
    Some((owner, repo))
}

/// Downloads the newest `.exe` asset of a GitHub repository's releases into
/// `dest`, clearing any earlier one first. Prints the saved path on success.
pub fn license_fix_script(owner: &str, repo: &str, dest: &Path) -> String {
    let api = format!("https://api.github.com/repos/{owner}/{repo}");
    let dest_q = shq(&dest.to_string_lossy());
    let label = format!("{owner}/{repo}");
    format!(r#"set -u
api={api}
dest={dest_q}
hdr='Accept: application/vnd.github+json'
mkdir -p "$dest" || {{ echo "[ERROR] Could not create $dest"; exit 2; }}
echo "Looking up the latest release of {label}..."
pick() {{ grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]+\.[Ee][Xx][Ee]"' | sed -E 's/.*"(https?[^"]+)".*/\1/' | head -1; }}
url=$(curl -fsSL -H "$hdr" "$api/releases/latest" 2>/dev/null | pick)
if [ -z "$url" ]; then
    echo "No .exe in the latest release; scanning every release..."
    url=$(curl -fsSL -H "$hdr" "$api/releases" 2>/dev/null | pick)
fi
if [ -z "$url" ]; then
    echo "[ERROR] No .exe asset found in the releases of {label}."
    exit 3
fi
name=${{url##*/}}
case "$name" in *[!A-Za-z0-9._-]*|'') name=licensefix.exe ;; esac
echo "Latest tool: $name"
rm -f "$dest"/*.exe "$dest"/*.EXE 2>/dev/null || true
echo "Downloading $name..."
curl -fL --progress-bar -o "$dest/$name" "$url" || {{ echo "[ERROR] Download failed."; exit 4; }}
echo "[DONE] saved $dest/$name"
"#)
}

pub fn resolve_prefix_program(profile: &Profile, input: &str) -> Result<PathBuf, String> {
    let cfg = read_config_values(profile);
    let prefix = effective_prefix(profile, &cfg);
    let raw = input.trim().trim_matches('"');
    if raw.is_empty() {
        return Err("enter a program path in the prefix.".into());
    }
    let normalized = raw.replace('\\', "/");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(rest) = normalized.strip_prefix("C:/").or_else(|| normalized.strip_prefix("c:/")) {
        candidates.push(prefix.join("drive_c").join(rest));
    } else if let Some(rest) = normalized.strip_prefix("Z:/").or_else(|| normalized.strip_prefix("z:/")) {
        candidates.push(PathBuf::from("/").join(rest));
    } else if normalized.starts_with('/') {
        candidates.push(PathBuf::from(&normalized));
    } else {
        let p = PathBuf::from(&normalized);
        candidates.push(prefix.join(&p));
        candidates.push(prefix.join("drive_c").join(&p));
        if !normalized.to_lowercase().ends_with(".exe") {
            candidates.push(prefix.join(format!("{normalized}.exe")));
            candidates.push(prefix.join("drive_c").join(format!("{normalized}.exe")));
        }
    }
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(format!(
        "program not found in prefix {}. Use the full path, for example C:\\Program Files\\...\\app.exe",
        prefix.display()
    ))
}

pub fn is_font(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|ext|
        ["ttf", "otf", "ttc"].iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

pub fn is_font_zip(path: &Path) -> bool {
    path.extension().is_some_and(|s| s.eq_ignore_ascii_case("zip"))
}

fn is_zip(path: &Path) -> bool { path.extension().is_some_and(|s| s.eq_ignore_ascii_case("zip")) }

/// Which editor a file or folder holds: 0 Premiere Pro, 1 After Effects, none
/// for plug-ins and everything else. Of a ZIP only the names are read, by
/// Python because these packages are often ZIP64.
pub fn editor_package(path: &Path) -> Option<usize> {
    if path.is_dir() {
        if path.join("AfterFX.exe").is_file() || path.join("Support Files/AfterFX.exe").is_file() { return Some(1) }
        let setup = path.join("Set-up.exe").is_file() && path.join("products/PPRO").is_dir();
        return (setup || path.join("Adobe Premiere Pro.exe").is_file()).then_some(0);
    }
    if !is_zip(path) { return None }
    let out = command("python3").args(["-I", "-c", "import sys, zipfile\nprint('\\n'.join(zipfile.ZipFile(sys.argv[1]).namelist()).encode('utf-8', 'replace').decode().lower())"])
        .arg(path).env("PYTHONIOENCODING", "utf-8").output().ok().filter(|o| o.status.success())?;
    let names = String::from_utf8_lossy(&out.stdout);
    let has = |file: &str, package: &str| names.lines().any(|n| {
        let name = n.rsplit('/').next().unwrap_or(n);
        format!("/{n}").ends_with(file) || name.starts_with(package) && name.ends_with(".zip")
    });
    if has("/support files/afterfx.exe", "adobeaftereffects") { Some(1) }
    else { has("/adobe premiere pro.exe", "adobepremierepro").then_some(0) }
}

pub const FONT_SOURCES: [&str; 6] = ["Auto", "Google Fonts", "1001 Fonts", "DaFont", "Font.Download", "FontSpace"];

/// Pass both editors' configured runners to the installer. It checks which
/// prefixes are still active after the download and the administrator prompt.
pub fn font_refresh_env(cmd: &mut Command, profiles: &[Profile]) -> std::io::Result<()> {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/font-change.exe"));
    if bytes.is_empty() { return Err(std::io::Error::other("No Windows font helper in this build")) }
    cmd.env("NUX_FONT_NOTIFY", bundled_helper("font-change.exe", bytes)?)
        .env("NUX_FONT_RUN", network_helper()?);
    for p in profiles {
        let cfg = read_config_values(p);
        let prefix = effective_prefix(p, &cfg);
        let home = effective_home(p, &cfg);
        let runner = effective_runner(p, &cfg, &home);
        cmd.env(format!("NUX_FONT_PREFIX_{}", p.kind), &prefix)
            .env(format!("NUX_FONT_WINE_{}", p.kind), runner.join("wine"))
            .env(format!("NUX_FONT_MODE_{}", p.kind), network_mode(&prefix, p.kind));
    }
    Ok(())
}

/// A font one of the sites offers.
#[derive(Clone, Debug, PartialEq)]
pub struct FontHit {
    pub name: String,
    /// Author, license and site in one line.
    pub about: String,
    pub link: String,
    pub picture: Option<FontPicture>,
}

/// The font's name written in it: how much ink each pixel has.
#[derive(Clone, Debug, PartialEq)]
pub struct FontPicture { pub width: u32, pub height: u32, pub ink: Vec<u8> }

impl FontPicture {
    fn read(file: &[u8]) -> Option<Self> {
        // Sites draw black letters, on white or on nothing.
        let mut reader = image::ImageReader::new(std::io::Cursor::new(file)).with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(4096), Some(1024));
        reader.limits(limits);
        let picture = reader.decode().ok()?.into_luma_alpha8();
        let (width, height) = picture.dimensions();
        let ink = |x: u32, y: u32| { let [light, alpha] = picture.get_pixel(x, y).0; let ink = u32::from(255 - light) * u32::from(alpha) / 255; if ink < 16 { 0 } else { ink as u8 } }; // JPEG leaves faint specks.
        // Cut the empty border, which differs from site to site.
        let used = |x: u32, y: u32| ink(x, y) > 24;
        let left = (0..width).find(|&x| (0..height).any(|y| used(x, y)))?;
        let right = (0..width).rfind(|&x| (0..height).any(|y| used(x, y)))?;
        let top = (0..height).find(|&y| (0..width).any(|x| used(x, y)))?;
        let bottom = (0..height).rfind(|&y| (0..width).any(|x| used(x, y)))?;
        let pixels = (top..=bottom).flat_map(|y| (left..=right).map(move |x| (x, y))).map(|(x, y)| ink(x, y)).collect();
        Some(Self { width: right - left + 1, height: bottom - top + 1, ink: pixels })
    }

    /// The letters in one color.
    pub fn rgba(&self, [r, g, b]: [u8; 3]) -> Vec<u8> { self.ink.iter().flat_map(|a| [r, g, b, *a]).collect() }
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|k| *k == c)?;
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 { count -= 8; out.push((bits >> count) as u8); }
    }
    Some(out)
}

/// What `fonts.py search` printed: the fonts, and the sites that did not answer.
pub fn font_hits(output: &str) -> (Vec<FontHit>, String) {
    let hits = output.lines().filter_map(|line| {
        let [name, author, license, site, link, picture] = line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        let about = [author, license, site].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        Some(FontHit { name: name.into(), about, link: link.into(), picture: base64(picture).and_then(|file| FontPicture::read(&file)) })
    }).collect();
    (hits, output.lines().find_map(|l| l.strip_prefix('!')).unwrap_or_default().to_owned())
}

pub fn search_fonts(source: &str, query: &str) -> std::io::Result<(Vec<FontHit>, String)> {
    let out = command("python3").args(["-IB", "-c", include_str!("fonts.py"), "search", source, query])
        .env("PYTHONIOENCODING", "utf-8").stdin(std::process::Stdio::null()).output()?;
    if !out.status.success() { return Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("The search stopped.").to_owned())) }
    Ok(font_hits(&String::from_utf8_lossy(&out.stdout)))
}

/// A font that NuxApps installed for all users.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnFont {
    /// Its folder below NuxApps' own font folder.
    pub folder: String,
    pub name: String,
    pub about: String,
}

pub fn own_fonts() -> Vec<OwnFont> {
    let out = command("python3").args(["-IB", "-c", include_str!("fonts.py"), "list"])
        .env("PYTHONIOENCODING", "utf-8").stdin(Stdio::null()).output();
    out.map_or_else(|_| Vec::new(), |out| read_own_fonts(&String::from_utf8_lossy(&out.stdout)))
}

fn read_own_fonts(list: &str) -> Vec<OwnFont> {
    list.lines().filter_map(|line| {
        let [folder, name, files, site] = line.split('\t').collect::<Vec<_>>()[..] else { return None };
        let site = if site.is_empty() { "From your files" } else { site };
        let about = if files == "1" { site.to_owned() } else { format!("{site} · {files} files") };
        Some(OwnFont { folder: folder.into(), name: name.into(), about })
    }).collect()
}

pub fn is_web_link(text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    !text.contains(char::is_whitespace) && (text.starts_with("https://") || text.starts_with("http://")
        || ["www.", "dafont.com/", "dl.dafont.com/", "1001fonts.com/", "fonts.google.com/", "font.download/", "fontspace.com/"].iter().any(|s| text.starts_with(s)))
}

/// A link that surely leads to one font, so it needs no button.
pub fn is_font_link(text: &str) -> bool {
    if !is_web_link(text) { return false }
    let text = text.trim().to_ascii_lowercase();
    let rest = text.split_once("://").map_or(text.as_str(), |(_, rest)| rest);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let file = path.split(['?', '#']).next().unwrap_or_default();
    match host.strip_prefix("www.").unwrap_or(host) {
        "dafont.com" => file.ends_with(".font"),
        "dl.dafont.com" => path.contains("?f="),
        "1001fonts.com" => file.ends_with("-font.html") || file.ends_with(".zip"),
        "fonts.google.com" => file.contains("specimen/"),
        "font.download" => file.starts_with("font/") || file.starts_with("dl/font/"),
        "fontspace.com" => file.starts_with("get/family/")
            || file.rsplit_once("-font-f").is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())),
        _ => is_font(Path::new(file)),
    }
}

pub fn font_command(args: &[&str]) -> String {
    let args = args.iter().map(|s| shq(s)).collect::<Vec<_>>().join(" ");
    format!("python3 -IBu -c {} {args}", shq(include_str!("fonts.py")))
}

/// PremiereNux uses Xvfb only for unattended Windows setup. NuxFX dispatches
/// shared installers by their first argument, so the package must come first.
pub fn plugin_install_command(profile: &Profile, tool: &str, source: &Path) -> String {
    let install = format!("{tool} {}", shq(&source.to_string_lossy()));
    let ext = source.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if !matches!(ext.as_str(), "exe" | "msi" | "rar" | "7z" | "zip") { return install }
    if profile.kind == 1 {
        // NuxFX handles ZIP itself and its own parser has no --interactive option.
        if ext == "zip" { return install }
        let cfg = read_config_values(profile);
        if cfg.get("AEGNUX_SHARED").is_none_or(|v| v.trim_matches(['\'', '"']) != "1")
            && !effective_prefix(profile, &cfg).join(".nuxfx-shared").is_file() { return install }
    }
    format!("if command -v Xvfb >/dev/null; then {install}; else {install} --interactive; fi")
}

pub fn plugin_tool_path(profile: &Profile) -> Option<PathBuf> {
    let home_script = effective_home(profile, &read_config_values(profile)).join("scripts/install_plugin.sh");
    if home_script.is_file() {
        return Some(home_script);
    }
    let repo_script = expand_path(&profile.repo_path).join("scripts/install_plugin.sh");
    if repo_script.is_file() {
        return Some(repo_script);
    }
    None
}

pub fn kill_app_script(profile: &Profile) -> String {
    let (app_name, pattern, home_expr) = if profile.kind == 0 {
        (
            "Premiere Pro",
            "Adobe Premiere Pro[.]exe",
            "$PRNUX_HOME",
        )
    } else {
        (
            "After Effects",
            "AfterFX[.]exe",
            "$AEGNUX_HOME",
        )
    };
    r#"app="__APP__"
pattern='__PATTERN__'
raw="$WINEPREFIX"
prefix=$(readlink -f "$raw" 2>/dev/null || printf '%s' "$raw")
echo "Stopping $app in $prefix..."
prefix_pids() {
    for p in /proc/[0-9]*; do
        pid=${p##*/}
        [ "$pid" = "$$" ] && continue
        comm=$(cat "$p/comm" 2>/dev/null || true)
        case "$comm" in bash|sh|dash|zsh|fish|stdbuf|grep|tr|cat|readlink|sleep|timeout) continue ;; esac
        tr '\0' '\n' 2>/dev/null < "$p/environ" | grep -qxF -e "WINEPREFIX=$prefix" -e "WINEPREFIX=$raw" || continue
        tr '\0' ' ' 2>/dev/null < "$p/cmdline" | grep -qE "$1" && echo "$pid"
    done
}
pids=$(prefix_pids "$pattern")
if [ -n "$pids" ]; then
    echo "Stopping $app (PIDs: $pids)..."
    kill -TERM $pids 2>/dev/null || true
    for _ in 1 2 3 4 5; do
        sleep 1
        pids=$(prefix_pids "$pattern")
        [ -z "$pids" ] && break
    done
    if [ -n "$pids" ]; then
        echo "Force stopping (PIDs: $pids)..."
        kill -KILL $pids 2>/dev/null || true
    fi
else
    echo "[INFO] $app is not running in this prefix"
fi
server="__HOMEEXPR__/runner/bin/wineserver"
if [ ! -f "$prefix/.nuxfx-shared" ] && [ -x "$server" ]; then
    echo "Stopping the Wine server for this prefix..."
    WINEPREFIX="$prefix" timeout 8 "$server" -k 2>/dev/null || true
fi
echo "[DONE] $app stopped"
"#
    .replace("__APP__", app_name)
    .replace("__PATTERN__", pattern)
    .replace("__HOMEEXPR__", home_expr)
}

pub fn collect_versions(profile: &Profile) -> (String, Vec<Version>) {
    let repo = expand_path(&profile.repo_path);
    if !repo.is_dir() {
        return ("repository missing".into(), Vec::new());
    }
    let repo_s = repo.to_string_lossy().to_string();
    let hash = run_capture("git", &["-C", &repo_s, "rev-parse", "--short", "HEAD"], None)
        .unwrap_or_else(|| "?".into());
    let branch = run_capture("git", &["-C", &repo_s, "rev-parse", "--abbrev-ref", "HEAD"], None)
        .unwrap_or_else(|| "?".into());
    let branch = if branch == "HEAD" { "detached".to_string() } else { branch };
    let dirty = run_capture(
        "git",
        &["-C", &repo_s, "status", "--porcelain", "--untracked-files=no"],
        None,
    )
    .map(|s| !s.is_empty())
    .unwrap_or(false);
    let tag = run_capture("git", &["-C", &repo_s, "describe", "--tags", "--exact-match", "HEAD"], None);
    let mut info = match tag {
        Some(t) => format!("{t} ({branch} @ {hash})"),
        None => format!("{branch} @ {hash}"),
    };
    if dirty {
        info.push_str(" (modified)");
    }

    let mut entries: Vec<Version> = Vec::new();
    let mut tags: Vec<String> = run_capture("git", &["-C", &repo_s, "tag", "--sort=-v:refname"], None)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let version_tags: Vec<String> = tags
        .iter()
        .filter(|t| t.starts_with('v') && t.chars().nth(1).map(|c| c.is_ascii_digit()).unwrap_or(false))
        .cloned()
        .collect();
    if !version_tags.is_empty() {
        tags = version_tags;
    }
    for tag in tags.iter().take(6) {
        let detail = run_capture("git", &["-C", &repo_s, "log", "-1", "--format=%h %cs %s", tag], None)
            .unwrap_or_default();
        entries.push(Version {
            label: tag.as_str().into(),
            detail: detail.replace('\n', " ").into(),
            reference: tag.as_str().into(),
        });
    }
    if let Some(log) = run_capture(
        "git",
        &["-C", &repo_s, "log", "-n", "6", "--format=%h%x1f%cs%x1f%s"],
        None,
    ) {
        for line in log.lines() {
            let parts: Vec<&str> = line.splitn(3, '\u{1f}').collect();
            if parts.len() < 3 {
                continue;
            }
            let (h, date, subject) = (parts[0], parts[1], parts[2]);
            let label = if h == hash {
                format!("commit {h} (current)")
            } else {
                format!("commit {h}")
            };
            entries.push(Version {
                label: label.into(),
                detail: format!("{date} {subject}").into(),
                reference: h.into(),
            });
        }
    }
    (info, entries)
}

pub fn switch_version_command(profile: &Profile, reference: &str) -> String {
    let repo = expand_path(&profile.repo_path);
    let repo_s = shq(&repo.to_string_lossy());
    let refq = shq(reference.trim());
    format!(
        "set -e; cd {repo}; echo \"Fetching tags and branches...\"; git fetch --tags --prune origin; REF={refq}; if git rev-parse --verify --quiet \"refs/remotes/origin/$REF\" >/dev/null && ! git rev-parse --verify --quiet \"refs/heads/$REF\" >/dev/null; then git checkout -B \"$REF\" \"origin/$REF\"; else git checkout \"$REF\"; fi; echo; echo \"Now at:\"; git --no-pager log -1 --oneline; echo; echo \"Running installer...\"; bash install.sh {args}",
        repo = repo_s,
        refq = refq,
        args = install_args(profile)
    )
}

pub fn switch_latest_command(profile: &Profile) -> String {
    let repo = expand_path(&profile.repo_path);
    let repo_s = shq(&repo.to_string_lossy());
    format!(
        "set -e; cd {repo}; echo \"Fetching latest...\"; git fetch --tags --prune origin; git remote set-head origin -a >/dev/null 2>&1 || true; BR=$(git symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null | sed 's|^origin/||'); [ -n \"$BR\" ] || BR=main; echo \"Switching to $BR...\"; git checkout \"$BR\"; git pull --ff-only; echo; echo \"Now at:\"; git --no-pager log -1 --oneline; echo; echo \"Running installer...\"; bash install.sh {args}",
        repo = repo_s,
        args = install_args(profile)
    )
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n... [truncated]");
    out
}

pub fn run_shell_capture(profile: &Profile, script: &str) -> String {
    let mut cmd = command("bash");
    cmd.args(["-c", script])
        .stdin(Stdio::null())
        .env("TERM", "dumb")
        .env("NO_COLOR", "1");
    apply_profile_env(&mut cmd, profile);
    match cmd.output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                if !text.trim().is_empty() {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            text.trim().to_string()
        }
        Err(e) => format!("could not run command: {e}"),
    }
}

pub fn build_bug_report(profile: &Profile, app_title: &str, ui_logs: &[String]) -> String {
    let uname = run_capture("uname", &["-srm"], None).unwrap_or_default();
    let os_pretty = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("PRETTY_NAME=")
                    .map(|v| v.trim().trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| "Linux".into());
    let gpu = run_shell_capture(
        profile,
        "command -v lspci >/dev/null 2>&1 && lspci | grep -Ei 'vga|3d|display' || true",
    );
    let wine = expand_path(&profile.home).join("runner/bin/wine");
    let wine_ver = if wine.is_file() {
        run_capture(&wine.to_string_lossy(), &["--version"], None).unwrap_or_default()
    } else {
        String::new()
    };
    let (status, _, _) = refresh_status(profile);

    let repo = expand_path(&profile.repo_path);
    let mut git_info = String::from("repository missing\n");
    if repo.is_dir() {
        let repo_s = repo.to_string_lossy().to_string();
        let branch = run_capture("git", &["-C", &repo_s, "rev-parse", "--abbrev-ref", "HEAD"], None)
            .unwrap_or_else(|| "?".into());
        let head = run_capture("git", &["-C", &repo_s, "log", "-1", "--oneline"], None)
            .unwrap_or_else(|| "?".into());
        let remote = run_capture("git", &["-C", &repo_s, "remote", "get-url", "origin"], None)
            .unwrap_or_else(|| "?".into());
        let dirty = run_capture(
            "git",
            &["-C", &repo_s, "status", "--porcelain", "--untracked-files=no"],
            None,
        )
        .unwrap_or_default();
        git_info = format!(
            "branch: {branch}\nhead: {head}\norigin: {remote}\nchanges:\n{}\n",
            if dirty.is_empty() { "  none" } else { &dirty }
        );
    }

    let doctor_script = if profile.kind == 0 {
        effective_home(&profile, &read_config_values(&profile)).join("scripts/doctor.sh")
    } else {
        expand_path(&profile.repo_path).join("scripts/doctor.sh")
    };
    let doctor = if doctor_script.is_file() {
        run_shell_capture(
            profile,
            &format!("timeout 30 bash {}", shq(&doctor_script.to_string_lossy())),
        )
    } else {
        format!("doctor.sh not found: {}", doctor_script.display())
    };

    let logs_dir = expand_path(&profile.home).join("logs");
    let latest_log = run_shell_capture(
        profile,
        &format!(
            r#"latest=$(cat {} 2>/dev/null || true); if [ -z "$latest" ] || [ ! -d "$latest" ]; then latest=$(ls -1dt {}/*/ 2>/dev/null | head -n 1); fi; if [ -n "$latest" ]; then for f in "$latest/err.log" "$latest/out.log"; do if [ -f "$f" ]; then echo "--- $f ---"; tail -n 50 "$f"; fi; done; fi"#,
            shq(&logs_dir.join("LATEST").to_string_lossy()),
            shq(&logs_dir.to_string_lossy())
        ),
    );

    let config_text = read_config(profile);
    let config_shown = if config_text.trim().is_empty() {
        "(empty or missing)\n".to_string()
    } else {
        config_text
    };

    let mut out = String::new();
    out.push_str("# NuxApps auto bug report\n\n");
    out.push_str(&format!(
        "- Time: {}\n- App: {app_title}\n- Status: {status}\n- System: {os_pretty} ({uname})\n",
        run_capture("date", &["-Iseconds"], None).unwrap_or_default()
    ));
    if !gpu.trim().is_empty() {
        out.push_str(&format!("- GPU: {}\n", gpu.trim().replace('\n', " / ")));
    }
    if !wine_ver.trim().is_empty() {
        out.push_str(&format!("- Wine: {}\n", wine_ver.trim()));
    }
    out.push_str(&format!(
        "- NuxApps: v{}\n- Repository: {}\n- Install folder: {}\n- Plug-in folder: {}\n- Install options: {}\n\n",
        env!("CARGO_PKG_VERSION"), profile.repo_path, profile.home, profile.ext_location, profile.install_options
    ));
    out.push_str("## Repository\n\n```\n");
    out.push_str(&git_info);
    out.push_str("```\n\n## Config file (");
    out.push_str(&profile.config_path);
    out.push_str(")\n\n```\n");
    out.push_str(&config_shown);
    if !config_shown.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("```\n\n## Doctor output\n\n```\n");
    out.push_str(&truncate_text(doctor.trim(), 3500));
    out.push_str("\n```\n\n## Last app log\n\n```\n");
    out.push_str(&truncate_text(
        if latest_log.trim().is_empty() { "(no app log found)" } else { latest_log.trim() },
        2500,
    ));
    out.push_str("\n```\n\n## Recent NuxApps log\n\n```\n");
    out.push_str(&truncate_text(&ui_logs.join("\n"), 5000));
    out.push_str("\n```\n");
    out
}

/// The reason in a start's log. `from` skips what earlier starts wrote.
pub fn last_launch_detail(path: &Path, from: u64) -> String {
    let bytes = fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(bytes.get(from as usize..).unwrap_or_default());
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| {
            line.starts_with("NuxApps:")
                || line.to_ascii_lowercase().contains("already running")
        })
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod suite_tests {
    use super::*;

    #[test]
    fn installers_use_the_desktop_only_when_needed() {
        let mut profiles = default_profiles();
        let root = std::env::temp_dir().join(format!("nuxapps-plugins-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let config = root.join("ae.conf");
        profiles[1].config_path = config.display().to_string();
        profiles[1].home = root.display().to_string();
        let check = |kind: usize, name: &str, xvfb: bool, interactive: bool| {
            let script = plugin_install_command(&profiles[kind], "printf '%s\\n'", Path::new(name));
            let setup = if xvfb { "Xvfb() { :; }" } else { "" };
            let out = command("/bin/bash").args(["-c", &format!("PATH=/nonexistent\n{setup}\n{script}")]).output().unwrap();
            assert!(out.status.success());
            let extra = if interactive { "--interactive\n" } else { "" };
            assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("{name}\n{extra}"));
        };
        check(0, "a 'package'.MSI", false, true);
        check(0, "archive.zip", false, true);
        check(0, "setup.exe", true, false);
        check(0, "effect.prm", false, false);
        check(1, "setup.exe", false, false);
        fs::write(&config, "AEGNUX_SHARED=1\n").unwrap();
        check(1, "setup.exe", false, true);
        check(1, "setup.7Z", true, false);
        check(1, "panel.zip", false, false);
        fs::remove_file(&config).unwrap();
        fs::create_dir(root.join("wineprefix")).unwrap();
        fs::write(root.join("wineprefix/.nuxfx-shared"), "").unwrap();
        check(1, "archive.rar", false, true);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sharing_is_taken_out_of_the_options_alone() {
        let mut ae = default_profiles().remove(1);
        ae.config_path = "/nonexistent".into();
        assert!(shared_mode(&ae));
        ae.install_options = without_option("--yes --shared --plugins '/a  b/--shared-fx'", "--shared");
        assert_eq!(ae.install_options, "--yes --plugins '/a  b/--shared-fx'");
        assert!(!shared_mode(&ae));
    }

    #[test]
    fn only_changes_to_the_program_are_updates() {
        let root = std::env::temp_dir().join(format!("nuxapps 'updates' {}", std::process::id()));
        let (up, here) = (root.join("up"), root.join("here"));
        fs::create_dir_all(&up).unwrap();
        let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").arg("-C").arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args)
            .stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success());
        let commit = |files: &[&str], message: &str| {
            for file in files {
                let path = up.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, message).unwrap();
            }
            git(&up, &["add", "-A"]);
            git(&up, &["commit", "-q", "-m", message]);
        };
        git(&up, &["init", "-q"]);
        commit(&["src/main.rs", "README.md"], "first");
        git(&root, &["clone", "-q", "up", "here"]);
        let check = || { git(&here, &["fetch", "-q"]); new_commits(&here, "HEAD") };
        assert_eq!(check(), (0, String::new()));
        commit(&["README.md", "GUIDE.md", "nuxlink/README.md", "docs/a.png", "tests/a.py", "assets/readme/b.png", "LICENSE", ".github/c.yml", ".gitignore"], "words");
        assert_eq!(check(), (0, String::new()));
        // One that changes both counts, and the words before it still do not.
        commit(&["src/main.rs", "README.md"], "a fix");
        commit(&["README.md"], "more words");
        let (count, commits) = check();
        assert!(count == 1 && commits.trim_end().ends_with(" a fix") && commits.lines().count() == 1, "{commits}");
        // Pulled but not built: the commit in the program decides.
        git(&here, &["tag", "built"]);
        git(&here, &["pull", "-q", "--ff-only"]);
        assert_eq!(new_commits(&here, "HEAD").0, 0);
        assert_eq!(new_commits(&here, "built").0, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_editor_is_not_taken_for_a_plugin() {
        let root = std::env::temp_dir().join(format!("nuxapps 'editor' {}", std::process::id()));
        fs::create_dir_all(root.join("AE/Support Files")).unwrap();
        fs::create_dir_all(root.join("Pack")).unwrap();
        fs::write(root.join("AE/Support Files/AfterFX.exe"), "MZ").unwrap();
        fs::write(root.join("Pack/Effect.aex"), "MZ").unwrap();
        assert_eq!(editor_package(&root.join("AE")), Some(1));
        assert_eq!(editor_package(&root.join("AE/Support Files")), Some(1));
        assert_eq!(editor_package(&root.join("Pack")), None);
        let zip = |members: &[&str]| {
            let path = root.join("İndirilen 2027.ZIP");
            let script = "import sys, zipfile\nwith zipfile.ZipFile(sys.argv[1], 'w') as z:\n for n in sys.argv[2:]: z.writestr(n, b'MZ')";
            assert!(Command::new("python3").args(["-I", "-c", script]).arg(&path).args(members).status().unwrap().success());
            editor_package(&path)
        };
        assert_eq!(zip(&["Set-up.exe", "products/AEFT/AdobeAfterEffects27AllTrial.zip"]), Some(1));
        assert_eq!(zip(&["Support Files/AfterFX.exe"]), Some(1));
        assert_eq!(zip(&["Set-up.exe", "products/PPRO/AdobePremierePro27AllTrial.zip"]), Some(0));
        assert_eq!(zip(&["Pack/Effect.aex", "Pack/Set-up.exe", "Pack/ğ.txt"]), None);
        fs::write(root.join("broken.zip"), "no").unwrap();
        assert_eq!(editor_package(&root.join("broken.zip")), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_fonts_are_distinct_from_plugin_packages() {
        for name in ["a.TTF", "b.otf", "c.TtC"] { assert!(is_font(Path::new(name))) }
        for name in ["a.ttf.exe", "b.zip", "c.prm"] { assert!(!is_font(Path::new(name))) }
    }

    #[test]
    fn a_default_is_known_by_every_way_to_write_it() {
        let fields = build_config_fields_with_values(&default_profiles()[1], &HashMap::from([("AEGNUX_GL_UPLOAD".to_string(), "1".to_string())]), None);
        let field = |key: &str| fields.iter().find(|f| f.def.key == key).unwrap();
        // On unless turned off: no value and 1 are the same, 0 is a change.
        let native = field("AEGNUX_NATIVE_LAUNCH");
        assert!(native.value == "1" && native.is_default("") && native.is_default("1") && !native.is_default("0") && native.same("", "1"));
        assert!(!field("AEGNUX_GL_UPLOAD").is_default(&field("AEGNUX_GL_UPLOAD").value));
        assert!(field("AEGNUX_WAYLAND").is_default("auto") && !field("AEGNUX_WAYLAND").is_default("0"));
        // A folder that has a default shows it; one without is empty.
        let logs = field("AEGNUX_LOG_DIR");
        assert!(logs.value.ends_with("/logs") && logs.is_default(&logs.value));
        assert!(!field("AEGNUX_PREFETCH_MB").is_default("128"));
        // The places of the installation are never taken for a default.
        assert!(!field("WINEPREFIX").is_default("") && !field("AE_DIR").same("", "/somewhere"));
        // The first entry of a choice is its default, so none may be empty.
        assert!(premiere_schema().iter().chain(nuxfx_schema()).all(|d| d.kind != FIELD_CHOICE || d.options.len() > 1));
    }

    #[test]
    fn github_links_split_into_owner_and_repo() {
        let ok = ("owner".to_string(), "repo".to_string());
        assert_eq!(github_owner_repo("https://github.com/owner/repo"), Some(ok.clone()));
        assert_eq!(github_owner_repo("https://github.com/owner/repo.git"), Some(ok.clone()));
        assert_eq!(github_owner_repo("https://github.com/owner/repo/"), Some(ok.clone()));
        assert_eq!(github_owner_repo("http://www.github.com/owner/repo/releases"), Some(ok.clone()));
        assert_eq!(github_owner_repo("github.com/owner/repo?tab=readme"), Some(ok.clone()));
        assert_eq!(github_owner_repo("  https://github.com/owner/repo  "), Some(ok.clone()));
        assert_eq!(github_owner_repo("https://gitlab.com/owner/repo"), None);
        assert_eq!(github_owner_repo("https://github.com/owner"), None);
        assert_eq!(github_owner_repo("not a url"), None);
    }

    #[test]
    fn a_start_is_not_blamed_on_an_earlier_one() {
        let path = std::env::temp_dir().join(format!("nuxapps-detail-{}", std::process::id()));
        fs::write(&path, "NuxApps: old trouble\n").unwrap();
        let from = fs::metadata(&path).unwrap().len();
        assert_eq!(last_launch_detail(&path, from), "");
        fs::write(&path, "NuxApps: old trouble\nNuxApps: new trouble\nother\n").unwrap();
        assert_eq!(last_launch_detail(&path, from), "NuxApps: new trouble");
        assert_eq!(last_launch_detail(&path, 9999), "");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn shared_install_uses_premiere_runtime_and_one_zip_argument() {
        let root = std::env::temp_dir().join(format!("NuxApps shared {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut profiles = default_profiles();
        for p in &mut profiles {
            let path = root.join(p.kind.to_string());
            p.home = path.display().to_string();
            p.config_path = path.join("config").display().to_string();
            p.repo_path = path.join("repo").display().to_string();
            fs::create_dir_all(path.join("repo/nuxlink/panel")).unwrap();
            fs::create_dir_all(path.join("repo/scripts")).unwrap();
        }
        profiles[1].source = "/tmp/İndirilenler/Test 'archive' $(false).ZIP".into();
        fs::write(root.join("0/repo/install.sh"), r#"set -eu
mkdir -p "$WINE_BIN_DIR" "$WINEPREFIX/drive_c/Program Files/Adobe/Adobe Premiere Pro 2027"
touch "$WINE_BIN_DIR/wine" "$WINEPREFIX/system.reg" "$WINEPREFIX/drive_c/Program Files/Adobe/Adobe Premiere Pro 2027/Adobe Premiere Pro.exe"
chmod +x "$WINE_BIN_DIR/wine"
"#).unwrap();
        fs::write(root.join("1/repo/install.sh"), r#"set -eu
[[ "$5" == --shared && "$6" == --ae-zip && "$7" == "$EXPECTED" && "$#" == 7 ]]
[[ -x "$WINE_BIN_DIR/wine" && -f "$WINEPREFIX/system.reg" ]]
mkdir -p "$AE_DIR"
touch "$AE_DIR/AfterFX.exe" "$WINEPREFIX/.nuxfx-shared"
echo installed >> "$3/log"
"#).unwrap();
        fs::write(root.join("1/repo/scripts/nuxlink.py"), r#"import os, sys
assert os.environ["PRNUX_PREFIX"] == os.environ["AEGNUX_PREFIX"]
assert "--plugins" not in sys.argv
"#).unwrap();
        for _ in 0..2 {
            assert!(Command::new("bash").args(["-c", &suite_command(&profiles, true).unwrap()])
                .env("EXPECTED", &profiles[1].source).status().unwrap().success());
        }
        assert!(!root.join("1/wineprefix").exists());
        assert_eq!(fs::read_to_string(root.join("1/log")).unwrap(), "installed\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn premiere_takes_a_shared_after_effects_along_and_after_effects_leaves_alone() {
        let root = std::env::temp_dir().join(format!("NuxApps 'remove' {}", std::process::id()));
        let mut profiles = default_profiles();
        for p in &mut profiles {
            let folder = root.join(p.kind.to_string());
            fs::create_dir_all(folder.join("repo")).unwrap();
            (p.repo_path, p.home, p.config_path) = (folder.join("repo").display().to_string(), folder.display().to_string(), folder.join("config").display().to_string());
        }
        assert!(uninstall_command(&profiles, 1, true).unwrap_err().contains("Update NuxFX first"));
        for k in 0..2 {
            fs::create_dir_all(root.join(format!("{k}/repo/scripts"))).unwrap();
            fs::write(root.join(format!("{k}/repo/scripts/uninstall.sh")),
                format!("echo \"{k} $* ${{PRNUX_HOME-}}${{AEGNUX_HOME-}} $WINEPREFIX\" >> \"${{{}%/*}}/../log\"\n", ["PRNUX_CONFIG", "AEGNUX_CONFIG"][k])).unwrap();
        }
        let prefix = root.join("0/wineprefix");
        let run = |kind, ae| {
            let _ = fs::remove_file(root.join("log"));
            let script = uninstall_command(&profiles, kind, ae).unwrap();
            assert!(Command::new("bash").args(["-c", &script]).env("PRNUX_HOME", "/wrong").env("AEGNUX_HOME", "/wrong").status().unwrap().success());
            fs::read_to_string(root.join("log")).unwrap()
        };
        let (pr, ae) = (format!("0 --yes {} {}\n", root.join("0").display(), prefix.display()), format!("1 --yes {} {}\n", root.join("1").display(), prefix.display()));
        // Each has its own Wine.
        assert_eq!(run(0, true), pr);
        fs::write(root.join("1/config"), format!("AEGNUX_SHARED=1\nWINEPREFIX={}\n", prefix.display())).unwrap();
        assert_eq!(run(0, true), format!("{ae}{pr}"));
        assert_eq!(run(0, false), pr);
        assert_eq!(run(1, true), ae);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn premiere_sources_reach_the_right_option() {
        let root = std::env::temp_dir().join(format!("nuxapps-source-{}", std::process::id()));
        for dir in ["media/products/PPRO", "app"] { fs::create_dir_all(root.join(dir)).unwrap(); }
        fs::write(root.join("media/Set-up.exe"), "").unwrap();
        fs::write(root.join("app/Adobe Premiere Pro.exe"), "").unwrap();
        let mut p = default_profiles().remove(0);
        for (source, flag) in [("media", "--setup"), ("media/Set-up.exe", "--setup"), ("Premiere.ZIP", "--setup"), ("app", "--premiere-dir")] {
            p.source = root.join(source).display().to_string();
            let args = installer_options(&p);
            assert_eq!(args[args.len() - 2..], [flag.to_string(), p.source.clone()]);
        }
        assert_eq!(editor_package(&root.join("media")), Some(0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_release_counts_as_an_update_when_its_commit_differs() {
        let (commit, other) = ("a".repeat(40), "b".repeat(40));
        let about = format!("commit {commit}\nsha256 x\n\n1234567 One change\n89abcde Another\n");
        assert_eq!(release_changes(&about, &other), (2, "1234567 One change\n89abcde Another".into()));
        assert_eq!(release_changes(&about, &commit), (0, String::new()));
        assert_eq!(release_changes(&format!("commit {commit}\n\n"), ""), (1, String::new()));
        for bad in ["", "<html>\n\nNot Found", "commit short\n\nx"] { assert_eq!(release_changes(bad, &other), (0, String::new())); }
    }

    #[test]
    fn the_update_command_runs_the_whole_script() {
        // An address that does not exist: the script has to get as far as the download and stop there.
        let home = std::env::temp_dir().join(format!("nuxapps-get-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let out = command("sh").args(["-c", &release_command()]).env("HOME", &home).env("NUXAPPS_URL", "file:///nowhere").output().unwrap();
        fs::remove_dir_all(&home).unwrap();
        assert!(!out.status.success());
        // GitHub runs the tests as root, which the script refuses.
        let root = run_capture("id", &["-u"], None).is_some_and(|id| id.trim() == "0");
        let expected = if root { "without sudo" } else { "The download failed." };
        assert!(String::from_utf8_lossy(&out.stderr).contains(expected), "{out:?}");
    }

    #[test]
    fn separate_installers_then_pair_and_reuse() {
        let root = std::env::temp_dir().join(format!("NuxApps 'suite' {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut profiles = default_profiles();
        for p in &mut profiles {
            let folder = root.join(p.kind.to_string());
            let repo = folder.join("repo");
            fs::create_dir_all(repo.join("nuxlink/panel")).unwrap();
            fs::create_dir_all(repo.join("scripts")).unwrap();
            p.repo_path = repo.display().to_string();
            p.home = folder.display().to_string();
            p.config_path = folder.join("config").display().to_string();
            p.install_options = "--yes --no-packages --source 'two words'".into();
            fs::write(repo.join("install.sh"), r#"set -eu
[[ "$6" == 'two words' && "$WINEPREFIX" == "$3/wineprefix" ]]
mkdir -p "$WINE_BIN_DIR" "$WINEPREFIX"
touch "$WINEPREFIX/system.reg" "$WINE_BIN_DIR/wine"
chmod +x "$WINE_BIN_DIR/wine"
if [[ -n "${AE_DIR:-}" ]]; then
    mkdir -p "$AE_DIR"
    touch "$AE_DIR/AfterFX.exe"
else
    dir="$WINEPREFIX/drive_c/Program Files/Adobe/Adobe Premiere Pro 2027"
    mkdir -p "$dir"
    touch "$dir/Adobe Premiere Pro.exe"
fi
echo installed >> "$3/log"
"#).unwrap();
        }
        fs::write(root.join("1/repo/scripts/nuxlink.py"), r#"import os, sys
assert os.environ["PRNUX_PREFIX"] != os.environ["AEGNUX_PREFIX"]
assert os.path.isfile(os.path.join(os.environ["AE_DIR"], "AfterFX.exe"))
assert sys.argv[-2:] == ["--plugins", "both"]
"#).unwrap();
        let run = || Command::new("bash").args(["-c", &suite_command(&profiles, true).unwrap()])
            .status().unwrap().success();
        fs::write(root.join("1/config"), format!("WINEPREFIX={}/0/wineprefix", root.display())).unwrap();
        assert!(!run());
        assert!(!root.join("0/log").exists());
        fs::remove_file(root.join("1/config")).unwrap();
        assert!(run());
        assert!(run());
        for p in &profiles {
            assert_eq!(fs::read_to_string(Path::new(&p.home).join("log")).unwrap(), "installed\n");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod font_tests {
    use super::*;

    #[test]
    fn installed_fonts_name_their_site_and_files() {
        let fonts = read_own_fonts("dafont/gotham\tGotham\t1\tDaFont\nlocal\tMy Font\t3\t\nnonsense\n");
        assert_eq!(fonts.iter().map(|f| (&*f.folder, &*f.name, &*f.about)).collect::<Vec<_>>(),
            [("dafont/gotham", "Gotham", "DaFont"), ("local", "My Font", "From your files · 3 files")]);
    }

    #[test]
    fn only_links_of_one_font_start_by_themselves() {
        for link in ["https://www.dafont.com/lemon-milk.font", "dafont.com/fr/lemon-milk.font?text=a", "https://dl.dafont.com/dl/?f=lemon_milk",
            "https://www.1001fonts.com/roboto-font.html", "https://fonts.google.com/specimen/Open+Sans?query=open", "https://example.org/a/My.TTF?raw=1",
            "https://font.download/font/lemon-milk", "https://www.fontspace.com/lemon-milk-font-f44669", "https://www.fontspace.com/get/family/3w797"] {
            assert!(is_font_link(link), "{link}");
        }
        for text in ["https://www.dafont.com/", "https://www.dafont.com/search.php?q=milk", "https://fonts.google.com/", "https://example.org/a.html", "https://www.dafont.com/le",
            "https://font.download/search?q=milk", "https://www.fontspace.com/category/food", "https://www.fontspace.com/popular-font-foundry"] {
            assert!(is_web_link(text) && !is_font_link(text), "{text}");
        }
        for text in ["Open Sans", "www", "/home/user/a.ttf", "file:///a.ttf", "see https://www.dafont.com/a.font"] { assert!(!is_web_link(text), "{text}"); }
    }

    #[test]
    fn search_output_becomes_fonts_with_trimmed_pictures() {
        // Black pixel at (2, 1) of a white 4x3 picture.
        let mut png = Vec::new();
        let picture = image::GrayImage::from_fn(4, 3, |x, y| image::Luma([if (x, y) == (2, 1) { 0 } else { 255 }]));
        picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let code: String = png.chunks(3).flat_map(|c| {
            let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
            (0..4).map(move |i| if i > c.len() { '=' } else { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"[(n >> (18 - 6 * i) & 63) as usize] as char })
        }).collect();
        let (hits, silent) = font_hits(&format!("Milk\tJ\u{f6}\t\tDaFont\thttps://d/milk.font\t{code}\nPlain\tA\tFree\tGoogle Fonts\thttps://g\t\nbroken\n!1001 Fonts\n"));
        assert_eq!((hits.len(), silent.as_str()), (2, "1001 Fonts"));
        assert_eq!((hits[0].about.as_str(), hits[0].picture.clone()), ("J\u{f6} · DaFont", Some(FontPicture { width: 1, height: 1, ink: vec![255] })));
        assert_eq!(hits[1].picture, None);
    }
}
