//! What the machine is doing: running editors, graphics card, disk use, and
//! the desktop's colors. Everything reads files under /proc and /sys, so a
//! look costs a few milliseconds and no helper process.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::backend::{command, expand_path, home_dir, read_sorted_entries};

/// One running editor: its processes added up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub processes: u32,
    pub memory_mb: u32,
    /// Processor time used so far, in clock ticks (100 a second on Linux).
    pub ticks: u64,
    /// Share of one processor since the last look, in percent.
    pub cpu: u32,
    pub seconds: u64,
}

/// Premiere Pro and After Effects, in the order of the profiles.
pub fn running(last: &[Option<Usage>; 2], elapsed: f32) -> [Option<Usage>; 2] {
    let mut found = [None::<Usage>; 2];
    let uptime = fs::read_to_string("/proc/uptime").ok()
        .and_then(|t| t.split('.').next()?.parse::<u64>().ok()).unwrap_or(0);
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name.as_encoded_bytes()[0].is_ascii_digit() { continue }
        let dir = entry.path();
        // The kernel keeps 15 letters of a name.
        let index = match fs::read_to_string(dir.join("comm")).as_deref().map(str::trim_end) {
            Ok("Adobe Premiere") => 0,
            Ok("AfterFX.exe") => 1,
            _ => continue,
        };
        let Ok(stat) = fs::read_to_string(dir.join("stat")) else { continue };
        let Some((_, fields)) = stat.rsplit_once(") ") else { continue };
        let field = |n: usize| fields.split(' ').nth(n - 3).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let usage = found[index].get_or_insert_with(Usage::default);
        usage.processes += 1;
        usage.memory_mb += (field(24) * 4096 >> 20) as u32;
        usage.ticks += field(14) + field(15);
        usage.seconds = usage.seconds.max(uptime.saturating_sub(field(22) / 100));
    }
    for (now, last) in found.iter_mut().zip(last) {
        if let (Some(now), Some(last)) = (now, last) {
            now.cpu = (now.ticks.saturating_sub(last.ticks) as f32 / elapsed.max(0.1)) as u32;
        }
    }
    found
}

/// Name and driver of every graphics card.
pub fn graphics() -> Vec<String> {
    let mut cards = Vec::new();
    for (_, dir) in read_sorted_entries(Path::new("/proc/driver/nvidia/gpus")) {
        let text = fs::read_to_string(dir.join("information")).unwrap_or_default();
        let model = text.lines().find_map(|l| l.strip_prefix("Model:")).map_or("NVIDIA", str::trim);
        let version = fs::read_to_string("/sys/module/nvidia/version").unwrap_or_default();
        cards.push(format!("{model} · driver {}", version.trim()));
    }
    for (name, dir) in read_sorted_entries(Path::new("/sys/class/drm")) {
        if !name.strip_prefix("card").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) { continue }
        let uevent = fs::read_to_string(dir.join("device/uevent")).unwrap_or_default();
        let value = |key: &str| uevent.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("").to_string();
        let driver = value("DRIVER=");
        if driver.is_empty() || driver == "nvidia" { continue }
        let vendor = match value("PCI_ID=").split(':').next() {
            Some("1002") => "AMD Radeon",
            Some("8086") => "Intel",
            Some("10DE") => "NVIDIA",
            _ => "Graphics",
        };
        cards.push(format!("{vendor} · {driver} driver"));
    }
    if cards.is_empty() && Path::new("/dev/dxg").exists() { cards.push("Direct3D 12 host (WSL)".into()) }
    cards
}

pub fn memory() -> String {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let read = |key: &str| text.lines().find_map(|l| l.strip_prefix(key))
        .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0) / 1048576.0;
    format!("{:.0} GB, {:.1} GB available", read("MemTotal:"), read("MemAvailable:"))
}

pub fn processor() -> String {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let model = text.lines().find_map(|l| l.strip_prefix("model name")).and_then(|l| l.split_once(": ")).map_or("", |v| v.1);
    let threads = text.lines().filter(|l| l.starts_with("processor")).count();
    format!("{model} · {threads} threads")
}

/// A folder of an installation and the room it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder { pub name: String, pub path: PathBuf, pub bytes: u64 }

fn disk_use(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    let own = meta.blocks() * 512;
    if !meta.is_dir() { return own / meta.nlink().max(1) }
    own + fs::read_dir(path).into_iter().flatten().flatten().map(|e| disk_use(&e.path())).sum::<u64>()
}

/// The folders of `home`, largest first.
pub fn folders(home: &Path) -> Vec<Folder> {
    let mut out: Vec<Folder> = read_sorted_entries(home).into_iter()
        .filter(|(_, path)| path.is_dir() && !path.is_symlink())
        .map(|(name, path)| Folder { bytes: disk_use(&path), name, path })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    out
}

pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1000.0) } else { format!("{mb:.0} MB") }
}

/// Start logs a cleanup may remove: `ae_…`, `pr_…`, `run-….log` and
/// `install_….log`, older than a day and not the newest start.
pub fn old_logs(dir: &Path) -> Vec<PathBuf> {
    let newest = fs::read_to_string(dir.join("LATEST")).ok()
        .and_then(|t| Some(PathBuf::from(t.trim()).file_name()?.to_os_string()));
    read_sorted_entries(dir).into_iter().filter(|(name, path)| {
        let old = fs::symlink_metadata(path).ok()
            .and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|age| age.as_secs() > 86400);
        let dated = |prefix: &str, separator: char| name.strip_prefix(prefix).is_some_and(|rest|
            rest.len() >= 15 && rest.as_bytes()[..8].iter().all(u8::is_ascii_digit) && rest[8..].starts_with(separator));
        let start = path.is_dir() && !path.is_symlink() && (dated("ae_", '_') || dated("pr_", '_') || dated("premiere_", '_'));
        let file = path.is_file() && (dated("run-", '-') || dated("install_", '_'));
        old && (start || file) && newest.as_deref() != path.file_name()
    }).map(|(_, path)| path).collect()
}

/// Removes what [`old_logs`] lists; returns how many went and the room freed.
pub fn clean_logs(dir: &Path) -> (usize, u64) {
    let mut done = (0, 0);
    for path in old_logs(dir) {
        let bytes = disk_use(&path);
        let result = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        if result.is_ok() { done.0 += 1; done.1 += bytes }
    }
    done
}

/// What GNOME says about colors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desktop { pub dark: Option<bool>, pub accent: Option<u32>, pub wallpaper: Option<PathBuf> }

fn setting(schema: &str, key: &str) -> Option<String> {
    let out = command("gsettings").args(["get", schema, key]).stderr(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim().trim_matches('\'');
    (!text.is_empty()).then(|| text.to_string())
}

pub fn desktop() -> Desktop {
    let dark = setting("org.gnome.desktop.interface", "color-scheme").map(|v| v == "prefer-dark");
    let accent = setting("org.gnome.desktop.interface", "accent-color").and_then(|name| Some(match name.as_str() {
        "blue" => 0x3584e4, "teal" => 0x2190a4, "green" => 0x3a944a, "yellow" => 0xc88800, "orange" => 0xed5b00,
        "red" => 0xe62d42, "pink" => 0xd56199, "purple" => 0x9141ac, "slate" => 0x6f8396, _ => return None,
    }));
    let key = if dark == Some(true) { "picture-uri-dark" } else { "picture-uri" };
    let wallpaper = setting("org.gnome.desktop.background", key).and_then(|uri| file_uri(&uri));
    Desktop { dark, accent, wallpaper }
}

fn file_uri(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(unescape(uri.strip_prefix("file://")?)).into())
}

/// Text with its `%C4%9F` turned back into letters.
pub fn percent_decoded(text: &str) -> String { String::from_utf8_lossy(&unescape(text)).into_owned() }

fn unescape(text: &str) -> Vec<u8> {
    let text = text.as_bytes();
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let hex = text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (text[i], hex) {
            (b'%', Some(byte)) => { out.push(byte); i += 3 }
            (byte, _) => { out.push(byte); i += 1 }
        }
    }
    out
}

/// Option of the helper run of NuxApps that prints a picture's colors.
pub const COLORS_FLAG: &str = "--picture-colors";

/// The main colors of a picture, as Material You picks them. A second NuxApps
/// opens the picture and ends, so a 4K wallpaper never enters this process.
pub fn picture_colors(picture: &Path) -> Vec<u32> {
    let stamp = fs::metadata(picture).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let key = format!("{stamp} {}", picture.display());
    let cache = expand_path(&home_dir()).join(".cache/nuxapps/wallpaper");
    let parse = |line: &str| line.split(' ').filter_map(|v| u32::from_str_radix(v, 16).ok()).collect::<Vec<_>>();
    if let Some((colors, saved)) = fs::read_to_string(&cache).ok().as_deref().and_then(|t| t.split_once('\n')) {
        if saved == key && !colors.is_empty() { return parse(colors) }
    }
    let Ok(me) = std::env::current_exe() else { return Vec::new() };
    let Ok(out) = command(me).arg(COLORS_FLAG).arg(picture).output() else { return Vec::new() };
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !line.is_empty() {
        let _ = cache.parent().map(fs::create_dir_all);
        let _ = fs::write(&cache, format!("{line}\n{key}"));
    }
    parse(&line)
}

/// The helper run: decodes, shrinks, prints up to four colors.
pub fn print_picture_colors(picture: &Path) -> i32 {
    let Some(image) = image::ImageReader::open(picture).ok()
        .and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok()) else { return 1 };
    let pixels: Vec<u32> = image.thumbnail(128, 128).to_rgb8().pixels()
        .map(|p| u32::from_be_bytes([255, p[0], p[1], p[2]])).collect();
    let colors: Vec<String> = iron_engine_ui::design::color::quantizer::extract_seed_colors_scored(&pixels, 4).iter()
        .map(|c| format!("{:06x}", c.0 & 0xffffff)).collect();
    i32::from(writeln!(std::io::stdout(), "{}", colors.join(" ")).is_err())
}

/// A silent desktop notification, for a job that ended while NuxApps was not in front.
pub fn notify(title: &str, text: &str) {
    let _ = command("notify-send")
        .args(["--app-name=NuxApps", "--icon=nuxapps", "--hint=boolean:suppress-sound:true", title, text])
        .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_dated_logs_are_cleaned() {
        let dir = std::env::temp_dir().join(format!("nuxapps-logs-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for name in ["ae_20261201_101010", "ae_20261202_101010", "ae_20261203_101010", "asteria-support.8Hx6FuMK"] {
            fs::create_dir(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("out.log"), "x").unwrap();
        }
        for name in ["run-20261201-101010.log", "install_20261201_101010.log", "full-playback-20261226.png", "notes.log"] {
            fs::write(dir.join(name), "x").unwrap();
        }
        fs::write(dir.join("LATEST"), dir.join("ae_20261202_101010").display().to_string()).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86400);
        for (name, path) in read_sorted_entries(&dir) {
            if name != "ae_20261203_101010" { fs::File::open(path).unwrap().set_modified(old).unwrap() }
        }
        let names: Vec<String> = old_logs(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into()).collect();
        assert_eq!(names, ["ae_20261201_101010", "install_20261201_101010.log", "run-20261201-101010.log"]);
        assert_eq!(clean_logs(&dir).0, 3);
        assert!(dir.join("asteria-support.8Hx6FuMK/out.log").is_file() && dir.join("notes.log").is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn wallpaper_addresses_are_decoded() {
        assert_eq!(file_uri("file:///home/a/Duvar%20Ka%C4%9F%C4%B1d%C4%B1/1%.png"), Some("/home/a/Duvar Kağıdı/1%.png".into()));
        assert_eq!(file_uri("https://example.com/a.png"), None);
    }
}
