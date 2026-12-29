//! NuxLink: the panels that send clips from Premiere Pro to After Effects or Blender and bring the renders back.
//! Pairing itself is done by `scripts/nuxlink.py` of NuxFX, Blender by `scripts/nuxlink_blender.py` of PremiereNux;
//! this looks at the result.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::backend::*;
use crate::system::percent_decoded;

/// The job's name, shown while it runs.
pub const NAME: &str = "NuxLink";
const MEDIA_CORE: &str = "drive_c/Program Files/Adobe/Common/Plug-ins/7.0/MediaCore";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// An editor or a repository is missing.
    #[default] Unavailable,
    Off,
    /// Some links are gone or lead nowhere, for example after a repository moved.
    Broken,
    On,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Influx { #[default] Missing, Managed, Foreign }

/// Whether Blender is there and has the add-on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blender { #[default] Missing, Off, On }

/// A selection that was sent from Premiere Pro.
#[derive(Clone, Debug, PartialEq)]
pub struct Transfer { pub id: String, pub name: String, pub detail: String, pub rendered: bool, pub live: bool, pub folder: String }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NuxLink {
    pub link: Link,
    /// Both editors live in one Wine prefix.
    pub shared: bool,
    /// Effect bundles one editor takes from the other, in separate prefixes.
    pub effects: usize,
    pub influx: Influx,
    pub blender: Blender,
    /// Newest first.
    pub transfers: Vec<Transfer>,
    pub folder: String,
}

struct Places { prefixes: [PathBuf; 2], app: PathBuf, repos: [PathBuf; 2] }

fn places(pr: &Profile, ae: &Profile) -> Places {
    let cfg = read_config_values(ae);
    let prefix = effective_prefix(pr, &read_config_values(pr));
    Places {
        app: config_path_value(&cfg, "AE_DIR", effective_home(ae, &cfg).join("AE")),
        prefixes: [prefix.clone(), if shared_mode(ae) { prefix } else { effective_prefix(ae, &cfg) }],
        repos: [expand_path(&pr.repo_path), expand_path(&ae.repo_path)],
    }
}

fn store() -> PathBuf {
    std::env::var_os("NUXLINK_HOME").map_or_else(|| PathBuf::from(home_dir()).join(".local/share/nuxlink"), PathBuf::from)
}

pub fn look(profiles: &[Profile], ready: bool) -> NuxLink {
    let [pr, ae] = profiles else { return NuxLink::default() };
    NuxLink { blender: blender(Path::new(&home_dir())), ..look_in(&places(pr, ae), &store().join("jobs"), ready) }
}

const FLATPAK: &str = "app/org.blender.Blender";

/// Looks where the tool of PremiereNux looks too.
fn blender(home: &Path) -> Blender {
    let on_path = std::env::var_os("PATH").is_some_and(|dirs| std::env::split_paths(&dirs).any(|d| d.join("blender").is_file()));
    let flatpak = [home.join(".local/share/flatpak"), "/var/lib/flatpak".into()].iter().any(|d| d.join(FLATPAK).exists());
    let steam = home.join(".local/share/Steam/steamapps/common/Blender/blender").is_file();
    if !(on_path || flatpak || steam) { return Blender::Missing }
    let settings = if on_path || !flatpak {
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from).join("blender")
    } else { home.join(".var").join(FLATPAK).join("config/blender") };
    if added(&settings) { Blender::On } else { Blender::Off }
}

/// Each Blender version has its own settings; the newest counts.
fn added(settings: &Path) -> bool {
    let version = |name: &str| { let (a, b) = name.split_once('.')?; Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)) };
    read_sorted_entries(settings).into_iter().filter_map(|(name, path)| Some((version(&name)?, path))).max()
        .is_some_and(|(_, path)| path.join("extensions/user_default/nuxlink/__init__.py").is_file())
}

fn look_in(p: &Places, jobs: &Path, ready: bool) -> NuxLink {
    let [pr, fx] = &p.prefixes;
    let shared = fs::canonicalize(pr).ok() == fs::canonicalize(fx).ok();
    let mut links = vec![
        pr.join("drive_c/Program Files (x86)/Common Files/Adobe/CEP/extensions/org.buggingdev.nuxlink"),
        p.app.join("Scripts/ScriptUI Panels/NuxLink.jsx"),
        pr.join("drive_c/NuxLink"),
        fx.join("drive_c/NuxLink"),
    ];
    // Newer copies of NuxFX also listen for Premiere Pro without the panel.
    if fs::read_to_string(p.repos[1].join("scripts/nuxlink.py")).is_ok_and(|s| s.contains("Scripts/Startup/NuxLink.jsx")) {
        links.push(p.app.join("Scripts/Startup/NuxLink.jsx"));
    }
    let there = links.iter().filter(|l| l.is_symlink()).count();
    let whole = links.iter().filter(|l| l.is_symlink() && l.exists()).count();
    let tools = p.repos[0].join("nuxlink/panel").is_dir() && p.repos[1].join("scripts/nuxlink.py").is_file();
    let link = if whole == links.len() { Link::On } else if !ready || !tools { Link::Unavailable }
        else if there == 0 { Link::Off } else { Link::Broken };
    let borrowed = |prefix: &Path| read_sorted_entries(&prefix.join(MEDIA_CORE)).iter().filter(|(_, p)| p.is_symlink() && p.exists()).count();
    let influx = p.prefixes.iter().map(|prefix| {
        if !prefix.join(MEDIA_CORE).join("Autokroma Influx").exists() { Influx::Missing }
            else if prefix.join(".nux-influx.json").is_file() { Influx::Managed } else { Influx::Foreign }
    }).max_by_key(|i| *i as u8).unwrap_or_default();
    NuxLink {
        link, shared, influx,
        blender: Blender::Missing,
        effects: if shared { 0 } else { borrowed(pr) + borrowed(fx) },
        transfers: transfers(jobs),
        folder: jobs.display().to_string(),
    }
}

/// The time in a job's name, `NL<milliseconds>-<number>`.
fn sent_at(id: &str) -> Option<u64> {
    let (time, number) = id.strip_prefix("NL")?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if time.len() != 13 || !digits(time) || !digits(number) { return None }
    time.parse::<u64>().ok().map(|ms| ms / 1000)
}

fn ago(seconds: u64) -> String {
    let (n, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn transfers(jobs: &Path) -> Vec<Transfer> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut found: Vec<(u64, PathBuf)> = read_sorted_entries(jobs).into_iter().filter_map(|(id, path)| Some((sent_at(&id)?, path))).collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().take(20).filter_map(|(sent, path)| {
        let request = path.join("request.tsv");
        // The panels take no larger ones either.
        if fs::metadata(&request).ok()?.len() > 4 << 20 { return None }
        let text = fs::read_to_string(request).ok()?;
        let mut lines = text.trim_start_matches('\u{feff}').lines().filter(|l| !l.is_empty());
        let head: Vec<&str> = lines.next()?.split('\t').collect();
        let [kind, _, name, width, height, fps, start, end] = head[..] else { return None };
        if kind != "NUX1" { return None }
        let clips = lines.count();
        let seconds = end.trim().parse::<f64>().ok()? - start.parse::<f64>().ok()?;
        // The marker is written after the film is complete.
        let rendered = read_sorted_entries(&path).iter().any(|(name, done)| name.ends_with(".done") && done.with_extension("").is_file());
        Some(Transfer {
            id: path.file_name()?.to_string_lossy().into_owned(),
            name: percent_decoded(name),
            detail: format!("{clips} clip{}, {seconds:.1} s, {width} x {height}, {} fps, {}", if clips == 1 { "" } else { "s" },
                (fps.parse::<f64>().ok()? * 100.0).round() / 100.0, ago(now.saturating_sub(sent))),
            rendered,
            // After Effects names the live composition here.
            live: path.join("comp.tsv").is_file(),
            folder: path.display().to_string(),
        })
    }).collect()
}

/// The start of every call of NuxFX's pairing tool, with the places of this installation.
fn tool(profiles: &[Profile]) -> Result<String, String> {
    let [pr, ae] = profiles else { return Err("Both profiles are required.".into()) };
    let p = places(pr, ae);
    let script = p.repos[1].join("scripts/nuxlink.py");
    if !script.is_file() || !p.repos[0].join("nuxlink/panel").is_dir() { return Err("Get and update both editors' repositories first.".into()) }
    let quote = |path: &Path| shq(&path.to_string_lossy());
    Ok(format!("PRNUX_PREFIX={} AEGNUX_PREFIX={} AE_DIR={} python3 -IB {} --premiere-repo {}",
        quote(&p.prefixes[0]), quote(&p.prefixes[1]), quote(&p.app), quote(&script), quote(&p.repos[0])))
}

/// Connects the panels. Links that broke are taken away first.
pub fn connect(profiles: &[Profile], broken: bool, effects: bool) -> Result<String, String> {
    let tool = tool(profiles)?;
    let clean = if broken { format!("{tool} --unlink\n") } else { String::new() };
    Ok(format!("set -e\n{clean}{tool}{}", if effects { " --plugins both" } else { "" }))
}

pub fn disconnect(profiles: &[Profile]) -> Result<String, String> { Ok(format!("{} --unlink", tool(profiles)?)) }

pub fn influx(profiles: &[Profile], package: Option<&str>) -> Result<String, String> {
    let tool = tool(profiles)?;
    Ok(match package { Some(path) => format!("{tool} --influx {}", shq(path)), None => format!("{tool} --remove-influx") })
}

/// The call of PremiereNux's Blender tool.
pub fn blender_tool(profiles: &[Profile]) -> Result<PathBuf, String> {
    let script = profiles.first().map(|pr| expand_path(&pr.repo_path).join("scripts/nuxlink_blender.py")).unwrap_or_default();
    if script.is_file() { Ok(script) } else { Err("Update PremiereNux first.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn links_and_transfers_are_read_from_the_disk() {
        let root = std::env::temp_dir().join(format!("nuxapps-link-{}", std::process::id()));
        let p = Places {
            prefixes: [root.join("pr"), root.join("fx")], app: root.join("AE"), repos: [root.join("PremiereNux"), root.join("NuxFX")],
        };
        let jobs = root.join("jobs");
        let cep = root.join("pr/drive_c/Program Files (x86)/Common Files/Adobe/CEP/extensions");
        let panels = root.join("AE/Scripts/ScriptUI Panels");
        let core = [root.join("pr").join(MEDIA_CORE), root.join("fx").join(MEDIA_CORE)];
        for dir in [&jobs, &cep, &panels, &core[0].join("Own"), &core[1], &root.join("PremiereNux/nuxlink/panel"), &root.join("NuxFX/scripts")] { fs::create_dir_all(dir).unwrap() }
        fs::write(root.join("NuxFX/scripts/nuxlink.py"), "").unwrap();
        assert_eq!(look_in(&p, &jobs, false).link, Link::Unavailable);
        assert_eq!(look_in(&p, &jobs, true).link, Link::Off);

        symlink(root.join("PremiereNux/nuxlink/panel"), cep.join("org.buggingdev.nuxlink")).unwrap();
        assert_eq!(look_in(&p, &jobs, true).link, Link::Broken);
        symlink(root.join("NuxFX/scripts/nuxlink.py"), panels.join("NuxLink.jsx")).unwrap();
        for prefix in ["pr", "fx"] { symlink(&jobs, root.join(prefix).join("drive_c/NuxLink")).unwrap() }
        symlink(core[0].join("Own"), core[1].join("Own")).unwrap();
        let all = look_in(&p, &jobs, true);
        assert_eq!((all.link, all.shared, all.effects, all.influx), (Link::On, false, 1, Influx::Missing));
        fs::write(root.join("NuxFX/scripts/nuxlink.py"), "Path(\"Scripts/Startup/NuxLink.jsx\")").unwrap();
        assert_eq!(look_in(&p, &jobs, true).link, Link::Broken);
        let startup = root.join("AE/Scripts/Startup");
        fs::create_dir_all(&startup).unwrap();
        symlink(root.join("NuxFX/scripts/nuxlink.py"), startup.join("NuxLink.jsx")).unwrap();
        assert_eq!(look_in(&p, &jobs, true).link, Link::On);
        fs::remove_dir(root.join("PremiereNux/nuxlink/panel")).unwrap();
        fs::create_dir(root.join("PremiereNux/nuxlink/other")).unwrap();
        assert_ne!(look_in(&p, &jobs, true).link, Link::On);

        let job = jobs.join("NL1700000000000-42");
        fs::create_dir(&job).unwrap();
        fs::create_dir(jobs.join("NL17-1")).unwrap();
        fs::write(job.join("request.tsv"), "NUX1\towner\tD%C3%BC%C4%9F%C3%BCn%20filmi\t1920\t1080\t59.94005994\t10\t12.5\nZ%3A%2Fa.mp4\t10\t12.5\t0\ta").unwrap();
        fs::write(job.join("v1700000000001.mp4"), "film").unwrap();
        let sent = transfers(&jobs);
        assert_eq!((sent.len(), sent[0].name.as_str(), sent[0].rendered), (1, "Düğün filmi", false));
        assert!(sent[0].detail.starts_with("1 clip, 2.5 s, 1920 x 1080, 59.94 fps, "), "{}", sent[0].detail);
        fs::write(job.join("v1700000000001.mp4.done"), "4").unwrap();
        assert!(transfers(&jobs)[0].rendered && !transfers(&jobs)[0].live);
        fs::write(job.join("comp.tsv"), "Z%3A%2Fa.aep\tEdit").unwrap();
        assert!(transfers(&jobs)[0].live);

        for version in ["4.5", "5.3", "5.10"] { fs::create_dir_all(root.join("blender").join(version).join("extensions/user_default")).unwrap() }
        let addon = root.join("NuxFX/addon");
        fs::create_dir(&addon).unwrap();
        fs::write(addon.join("__init__.py"), "").unwrap();
        symlink(&addon, root.join("blender/5.3/extensions/user_default/nuxlink")).unwrap();
        assert!(!added(&root.join("blender")), "5.10 is newer than 5.3");
        symlink(&addon, root.join("blender/5.10/extensions/user_default/nuxlink")).unwrap();
        assert!(added(&root.join("blender")));
        fs::remove_dir_all(root).unwrap();
    }
}
