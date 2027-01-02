//! The state the interface shows and everything its buttons do.
//!
//! Signals live on the interface thread. Anything that can take time (git,
//! disks, installers, plug-in scans) runs on a worker thread and comes back
//! through [`on_ui`], so the window never waits for it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use iron_engine_ui::core::graph::ListSignal;
use iron_engine_ui::prelude::*;
use iron_engine_ui::services::widget_clipboard;

use crate::backend::*;
use crate::nuxlink::{self, NuxLink};
use crate::system::{self, Folder, Usage};
use crate::theme;

pub const APP_NAMES: [&str; 2] = ["PremiereNux", "NuxFX"];
pub const EDITORS: [&str; 2] = ["Premiere Pro", "After Effects"];
/// Lines the activity page keeps.
const LOG_LIMIT: usize = 5000;
/// Points of the memory and processor curves.
const HISTORY: usize = 40;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Page { #[default] Home, Plugins, Fonts, NuxLink, Activity, Config, Setup, Settings }

impl Page {
    pub const ALL: [Page; 8] = [Page::Home, Page::Plugins, Page::Fonts, Page::NuxLink, Page::Activity, Page::Config, Page::Setup, Page::Settings];
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine { pub id: u64, pub time: String, pub text: String, pub kind: LineKind }

/// Lines the activity page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogFilter { #[default] All, Problems, Steps }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Updates { pub available: bool, pub count: usize, pub commits: String }

/// What is known of one editor's installation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    pub status: String,
    pub repo_missing: bool,
    pub ready: bool,
    /// Its own internet is off.
    pub offline: bool,
    pub updates: Updates,
}

/// The list below the font search.
#[derive(Clone, Default)]
pub enum FontSearch {
    #[default]
    None,
    Running(String),
    /// What was searched, the fonts, and the sites that did not answer.
    Done(String, Rc<Vec<FontHit>>, String),
}

/// The install fields of the selected editor.
#[derive(Clone, Copy)]
pub struct Fields {
    pub repo: Signal<String>,
    pub home: Signal<String>,
    pub ext: Signal<String>,
    pub icon: Signal<String>,
    pub options: Signal<String>,
    pub source: Signal<String>,
}

#[derive(Clone, Copy)]
pub struct Ui {
    pub app: Signal<usize>,
    pub page: Signal<Page>,
    /// Grows when the page changes from outside the rail, which then follows.
    pub rail: Signal<u32>,
    pub look: Signal<Look>,
    /// Colors found in the wallpaper, the main one first.
    pub wallpaper: Signal<Vec<u32>>,
    pub fields: Fields,
    pub installs: Signal<[Install; 2]>,
    /// Editors whose updates are being looked for.
    pub checking: Signal<usize>,
    /// New versions of NuxApps itself.
    pub own_updates: Signal<Updates>,
    /// A new NuxApps is installed, and this is still the old one.
    pub restart: Signal<bool>,
    /// Name of the job that runs now.
    pub job: Signal<Option<String>>,
    /// Grows with every job that ended well.
    pub done: Signal<u32>,
    /// The last line a job wrote.
    pub job_line: Signal<String>,
    pub running: Signal<[Option<Usage>; 2]>,
    pub starting: Signal<[bool; 2]>,
    /// Memory (MB) and processor (%) of the running editor, oldest first.
    pub history: Signal<Vec<(f64, f64)>>,
    pub config: Signal<Vec<ConfigField>>,
    pub edits: Signal<usize>,
    /// Grows when the options are read again, so the page drops what was typed.
    pub config_read: Signal<u32>,
    /// The internet is off for: this editor, the plug-in tools.
    pub offline: Signal<[bool; 2]>,
    pub shared: Signal<bool>,
    pub prefix: Signal<String>,
    pub inventory: Signal<Option<Rc<PluginInventory>>>,
    pub plugin_status: Signal<String>,
    pub plugin_path: Signal<String>,
    pub font_family: Signal<String>,
    pub font_status: Signal<String>,
    pub font_source: Signal<&'static str>,
    pub font_search: Signal<FontSearch>,
    pub own_fonts: Signal<Vec<OwnFont>>,
    pub nuxlink: Signal<Option<NuxLink>>,
    pub plugin_filter: Signal<String>,
    pub program: Signal<String>,
    pub program_args: Signal<String>,
    pub license_url: Signal<String>,
    pub license_status: Signal<String>,
    pub shell: Signal<String>,
    pub version_info: Signal<String>,
    pub versions: Signal<Vec<Version>>,
    pub disks: Signal<Vec<Disk>>,
    pub folders: Signal<Option<Vec<Folder>>>,
    pub old_logs: Signal<usize>,
    pub machine: Signal<Vec<(&'static str, String)>>,
    pub log_filter: Signal<LogFilter>,
    pub log_search: Signal<String>,
}

impl Ui {
    /// The installation of the selected editor.
    pub fn install(&self) -> Install { let [a, b] = self.installs.get(); if self.app.get() == 0 { a } else { b } }

    fn change_install(&self, kind: usize, change: impl FnOnce(&mut Install)) {
        let mut all = self.installs.get();
        change(&mut all[kind]);
        self.installs.set_if_changed(all);
    }
}

/// What the disk says about an editor without asking git.
fn first_look(profile: &Profile) -> Install {
    let (status, repo_missing, ready) = refresh_status_fast(profile);
    let prefix = effective_prefix(profile, &read_config_values(profile));
    Install { status, repo_missing, ready, offline: network_mode(&prefix, profile.kind) == "offline", updates: Updates::default() }
}

#[derive(Default)]
struct Log { all: VecDeque<LogLine>, next: u64 }

thread_local! {
    static UI: Cell<Option<Ui>> = const { Cell::new(None) };
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static LOG: RefCell<Log> = RefCell::default();
    static SHOWN: RefCell<Option<Rc<ListSignal<LogLine>>>> = const { RefCell::new(None) };
    static EDITS: RefCell<HashMap<usize, HashMap<String, String>>> = RefCell::default();
    static SHELL: RefCell<Option<ShellSession>> = const { RefCell::new(None) };
}

static HANDLE: OnceLock<MainHandle> = OnceLock::new();
static DIALOGS: OnceLock<DialogService> = OnceLock::new();
static TOASTS: OnceLock<NotificationController> = OnceLock::new();
static INVENTORY_SEQ: AtomicU64 = AtomicU64::new(0);
static FONT_SEQ: AtomicU64 = AtomicU64::new(0);
/// Process group of the running job, 0 without one.
static JOB_PID: AtomicU32 = AtomicU32::new(0);
/// Lines waiting for the interface thread: a busy installer posts one job for many lines.
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Wakes the process monitor early.
static MONITOR: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

pub fn ui() -> Ui { UI.get().expect("the interface state exists before any widget") }

/// Runs `f` on the interface thread.
pub fn on_ui(f: impl FnOnce(Ui) + Send + 'static) {
    if let Some(handle) = HANDLE.get() { let _ = handle.post(move |_| f(ui())); }
}

/// Runs `work` on its own thread, then `show` with its result on the interface thread.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, show: impl FnOnce(Ui, T) + Send + 'static) {
    thread::spawn(move || {
        let result = work();
        on_ui(move |ui| show(ui, result));
    });
}

pub fn dialogs() -> &'static DialogService { DIALOGS.get().expect("set in start") }
pub fn toasts() -> &'static NotificationController { TOASTS.get().expect("set in start") }

/// Builds the state. The slow parts start in [`begin`].
pub fn start(handle: MainHandle, page: Page) -> Ui {
    let state = load_state();
    write_settings(&state);
    let text = || Signal::new(String::new());
    let ui = Ui {
        app: Signal::new(state.selected),
        page: Signal::new(page),
        rail: Signal::new(0),
        look: Signal::new(state.look),
        wallpaper: Signal::new(Vec::new()),
        fields: Fields { repo: text(), home: text(), ext: text(), icon: text(), options: text(), source: text() },
        installs: Signal::new([0, 1].map(|i| first_look(&state.profiles[i]))),
        checking: Signal::new(0),
        own_updates: Signal::new(Updates::default()),
        restart: Signal::new(false),
        job: Signal::new(None),
        done: Signal::new(0),
        job_line: text(),
        running: Signal::new([None; 2]),
        starting: Signal::new([false; 2]),
        history: Signal::new(Vec::new()),
        config: Signal::new(Vec::new()),
        edits: Signal::new(0),
        config_read: Signal::new(0),
        offline: Signal::new([false; 2]),
        shared: Signal::new(shared_mode(&state.profiles[1])),
        prefix: text(),
        inventory: Signal::new(None),
        plugin_status: text(),
        plugin_path: text(),
        font_family: text(),
        font_status: text(),
        font_source: Signal::new(FONT_SOURCES[0]),
        font_search: Signal::new(FontSearch::None),
        own_fonts: Signal::new(Vec::new()),
        nuxlink: Signal::new(None),
        plugin_filter: text(),
        program: text(),
        program_args: text(),
        license_url: Signal::new(state.license_url.clone()),
        license_status: text(),
        shell: text(),
        version_info: text(),
        versions: Signal::new(Vec::new()),
        disks: Signal::new(Vec::new()),
        folders: Signal::new(None),
        old_logs: Signal::new(0),
        machine: Signal::new(Vec::new()),
        log_filter: Signal::new(LogFilter::All),
        log_search: text(),
    };
    UI.set(Some(ui));
    let _ = DIALOGS.set(DialogService::new(handle.clone()));
    let _ = TOASTS.set(NotificationController::new().with_main_handle(handle.clone()).with_position(ToastPosition::BottomEnd));
    let _ = HANDLE.set(handle);
    let profile = state.profiles[state.selected].clone();
    STATE.set(Some(state));
    show_profile(&profile);
    log("[READY] NuxApps");
    ui
}

/// Starts the background work of a new window.
pub fn begin() {
    if let Err(err) = network_helper() { log(&format!("[ERROR] Network helper: {err}")); }
    if let Err(err) = font_watcher() { log(&format!("[WARN] New fonts need an editor restart: {err}")); }
    for profile in with_state(|s| s.profiles.clone()) { check_status(&profile, true) }
    check_own();
    refresh_desktop();
    page_opened(ui().page.get());
    thread::spawn(monitor);
}

pub fn profile() -> Profile {
    STATE.with_borrow(|s| s.as_ref().map(|s| s.profiles[s.selected].clone())).expect("set in start")
}

fn with_state<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    STATE.with_borrow_mut(|s| f(s.as_mut().expect("set in start")))
}

/// Takes the edited fields into the profile and writes the settings file.
/// Returns the profile the next action uses.
pub fn save_fields() -> Profile {
    let f = ui().fields;
    with_state(|s| {
        let p = &mut s.profiles[s.selected];
        let old = p.clone();
        p.repo_path = f.repo.get();
        p.home = f.home.get();
        p.ext_location = f.ext.get();
        p.icon_path = f.icon.get();
        p.install_options = f.options.get();
        p.source = f.source.get().trim().to_string();
        let new = p.clone();
        let changed = [&old.repo_path, &old.home, &old.ext_location, &old.icon_path, &old.install_options, &old.source]
            != [&new.repo_path, &new.home, &new.ext_location, &new.icon_path, &new.install_options, &new.source];
        if changed { write_settings(s) }
        new
    })
}

fn show_profile(profile: &Profile) {
    let ui = ui();
    batch(|| {
        ui.fields.repo.set(profile.repo_path.clone());
        ui.fields.home.set(profile.home.clone());
        ui.fields.ext.set(profile.ext_location.clone());
        ui.fields.icon.set(profile.icon_path.clone());
        ui.fields.options.set(profile.install_options.clone());
        ui.fields.source.set(profile.source.clone());
        if profile.kind == 1 { ui.shared.set(shared_mode(profile)); }
        show_config(profile, true);
        for text in [ui.plugin_path, ui.plugin_status, ui.plugin_filter] { text.set(String::new()); }
        ui.version_info.set("Loading…".into());
        ui.versions.set(Vec::new());
        ui.folders.set(None);
        ui.history.set(Vec::new());
        ui.inventory.set(None);
        show_network(profile);
    });
}

fn show_config(profile: &Profile, keep_edits: bool) {
    if !keep_edits { EDITS.with_borrow_mut(|e| e.remove(&profile.kind)); }
    let mut values = read_config_values(profile);
    let edits = EDITS.with_borrow(|e| e.get(&profile.kind).cloned().unwrap_or_default());
    let count = edits.len();
    values.extend(edits);
    ui().config.set(build_config_fields_with_values(profile, &values, None));
    ui().config_read.update(|n| *n += 1);
    ui().edits.set(count);
}

fn show_network(profile: &Profile) {
    let prefix = effective_prefix(profile, &read_config_values(profile));
    let offline = [profile.kind, 2].map(|role| network_mode(&prefix, role) == "offline");
    ui().offline.set_if_changed(offline);
    ui().change_install(profile.kind, |i| i.offline = offline[0]);
    ui().prefix.set_if_changed(prefix.display().to_string());
}

/// Loads what a page needs when it opens.
pub fn page_opened(page: Page) {
    match page {
        Page::Plugins => scan_plugins(false),
        Page::Fonts => background(own_fonts, |ui, fonts| { ui.own_fonts.set_if_changed(fonts); }),
        Page::NuxLink => look_at_nuxlink(),
        // With the changes that wait for Save.
        Page::Config => show_config(&profile(), true),
        Page::Setup => {
            refresh_versions(profile());
            background(list_disks, |ui, disks| { ui.disks.set_if_changed(disks); });
            measure_folders();
        }
        Page::Settings => if ui().machine.with(|m| m.is_empty()) {
            background(|| {
                let mut rows = vec![("Processor", system::processor()), ("Memory", system::memory())];
                rows.extend(system::graphics().into_iter().map(|card| ("Graphics", card)));
                let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
                let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
                rows.push(("Desktop", format!("{desktop} · {session}")));
                rows
            }, |ui, rows| { ui.machine.set(rows); });
        },
        _ => {}
    }
}

/// Opens a page from anywhere but the rail.
pub fn open_page(page: Page) {
    if ui().page.get() == page { return }
    go(page);
    ui().rail.update(|n| *n += 1);
}

pub fn go(page: Page) {
    let ui = ui();
    if ui.page.get() == page { return }
    save_fields();
    ui.page.set(page);
    page_opened(page);
}

pub fn select_app(index: usize) {
    let ui = ui();
    if ui.app.get() == index { return }
    save_fields();
    let profile = with_state(|s| {
        s.selected = index;
        write_settings(s);
        s.profiles[index].clone()
    });
    batch(|| {
        ui.app.set(index);
        show_profile(&profile);
    });
    theme::apply();
    check_status(&profile, true);
    page_opened(ui.page.get());
}

/// Selects an editor and does something with it.
pub fn with_app(index: usize, act: fn()) {
    select_app(index);
    act();
}

/// The first look at a profile reads no git; this one does, off the interface thread.
fn check_status(profile: &Profile, updates: bool) {
    let kind = profile.kind;
    let p = profile.clone();
    background(move || refresh_status(&p), move |ui, (status, missing, installed)| {
        ui.change_install(kind, |i| (i.status, i.repo_missing, i.ready) = (status, missing, installed));
    });
    if !updates { return }
    ui().checking.update(|n| *n += 1);
    let p = profile.clone();
    background(move || check_updates(&p), move |ui, (available, count, commits)| {
        ui.checking.update(|n| *n = n.saturating_sub(1));
        // Told once, not each time the editor is selected.
        if available && !commits.is_empty() && ui.installs.with(|all| all[kind].updates.commits != commits) {
            log(&format!("Updates for {} available:\n{}", EDITORS[kind], commits.lines().map(|l| format!("  - {l}\n")).collect::<String>()));
        }
        ui.change_install(kind, |i| i.updates = Updates { available, count, commits });
    });
}

pub fn check_updates_now() {
    log("[INFO] checking for updates...");
    save_fields();
    for profile in with_state(|s| s.profiles.clone()) { check_status(&profile, true) }
    check_own();
}

// ---- NuxApps itself ----

fn check_own() {
    if ui().restart.get() { return }
    let repo = own_repo();
    ui().checking.update(|n| *n += 1);
    background(move || repo.map_or_else(check_release, |repo| check_own_updates(&repo)), |ui, (count, commits)| {
        ui.checking.update(|n| *n = n.saturating_sub(1));
        if count > 0 && ui.own_updates.with(|u| u.commits != commits) {
            log(&format!("Updates for NuxApps available:\n{}", commits.lines().map(|l| format!("  - {l}\n")).collect::<String>()));
        }
        ui.own_updates.set_if_changed(Updates { available: count > 0, count, commits });
    });
}

pub fn update_own() {
    if !idle() { return }
    if ui().restart.get() { return restart() }
    if !ui().own_updates.with(|u| u.available) { return toast(Notification::info("No new NuxApps version found.").with_key("own")) }
    let script = own_repo().map_or_else(release_command, |repo| own_update_command(&repo));
    run_job(save_fields(), "NuxApps update", script, After::default(), |code| {
        if code != 0 { return }
        batch(|| {
            ui().own_updates.set(Updates::default());
            ui().restart.set(true);
        });
        confirm(ConfirmRequest::new("Restart NuxApps?", "The new version is installed and starts with the next NuxApps. Open editors stay open.")
            .with_accept_label("Restart").with_reject_label("Later"), restart);
    });
}

/// Only one NuxApps runs at a time, so the new one waits for this one to end.
pub fn restart() {
    if !idle() { return }
    save_fields();
    let started = command("sh").args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; exec \"$2\"", "nuxapps"])
        .arg(std::process::id().to_string()).arg(own_program()).process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match started {
        Ok(_) => on_main(|ctx| ctx.request_exit()),
        Err(e) => problem(format!("NuxApps did not restart: {e}. Close and open it.")),
    }
}

fn refresh_versions(profile: Profile) {
    let kind = profile.kind;
    background(move || collect_versions(&profile), move |ui, (info, versions)| {
        if ui.app.get() != kind { return }
        ui.version_info.set_if_changed(info);
        ui.versions.set_if_changed(versions);
    });
}

fn log_dir(profile: &Profile) -> PathBuf {
    let cfg = read_config_values(profile);
    effective_log_dir(profile.kind, &cfg, &effective_home(profile, &cfg))
}

pub fn measure_folders() {
    let profile = profile();
    let kind = profile.kind;
    background(move || {
        let home = effective_home(&profile, &read_config_values(&profile));
        (system::old_logs(&log_dir(&profile)).len(), system::folders(&home))
    }, move |ui, (logs, folders)| {
        if ui.app.get() != kind { return }
        ui.old_logs.set_if_changed(logs);
        ui.folders.set(Some(folders));
    });
}

pub fn clean_logs() {
    let dir = log_dir(&profile());
    confirm(ConfirmRequest::new("Clean old start logs?", format!(
        "Removes the logs of starts older than a day from {}. The newest start and other files stay.", dir.display()))
        .with_accept_label("Clean").with_reject_label("Keep"), move || {
        background(move || system::clean_logs(&dir), |_, (count, bytes)| {
            log(&format!("[OK] removed {count} old logs, {}", system::size(bytes)));
            toast(Notification::success(format!("Removed {count} old logs, {}", system::size(bytes))));
            measure_folders();
        });
    });
}

// ---- messages ----

pub fn toast(notification: Notification) { toasts().show(notification); }

fn problem(text: impl Into<String>) {
    let text = text.into();
    log(&format!("[ERROR] {text}"));
    // An error toast without a deadline would stay; the log keeps the text.
    toast(Notification::warning(text).with_key("problem"));
}

/// Asks first; `accepted` runs on the interface thread.
pub fn confirm(request: ConfirmRequest, accepted: impl FnOnce() + Send + 'static) {
    let reply = dialogs().confirm(request);
    thread::spawn(move || if matches!(reply.recv_timeout(Duration::from_secs(86400)), Ok(ConfirmResult::Accepted)) { on_ui(move |_| accepted()) });
}

// ---- log ----

pub fn shown_log() -> Rc<ListSignal<LogLine>> {
    SHOWN.with_borrow_mut(|s| s.get_or_insert_with(|| Rc::new(ListSignal::new(Vec::new(), |l: &LogLine| l.id))).clone())
}

fn passes(line: &LogLine, filter: LogFilter, search: &str) -> bool {
    (match filter {
        LogFilter::All => true,
        LogFilter::Problems => matches!(line.kind, LineKind::Error | LineKind::Warn),
        LogFilter::Steps => matches!(line.kind, LineKind::Title | LineKind::Ready | LineKind::Command | LineKind::Error),
    }) && (search.is_empty() || line.text.to_lowercase().contains(search))
}

pub fn log(chunk: &str) {
    if chunk.trim().is_empty() { return }
    let time = now_hm();
    let lines: Vec<String> = chunk.lines().filter_map(clean_line).collect();
    let (filter, search) = (ui().log_filter.get(), ui().log_search.get().to_lowercase());
    let shown = shown_log();
    let trimmed = LOG.with_borrow_mut(|log| {
        let mut new = Vec::with_capacity(lines.len());
        for text in lines {
            log.next += 1;
            let line = LogLine { id: log.next, time: time.clone(), kind: log_kind(&text), text };
            if passes(&line, filter, &search) { new.push(line.clone()) }
            log.all.push_back(line);
        }
        shown.extend(new);
        // Cut in blocks: removing one line for each new one would move the whole list every time.
        let trim = log.all.len() > LOG_LIMIT + 500;
        if trim { log.all.drain(..log.all.len() - LOG_LIMIT); }
        trim
    });
    if trimmed { filter_log() }
}

/// Shows again the lines that pass the filter and the search.
pub fn filter_log() {
    let (filter, search) = (ui().log_filter.get(), ui().log_search.get().to_lowercase());
    let lines = LOG.with_borrow(|log| log.all.iter().filter(|l| passes(l, filter, &search)).cloned().collect());
    shown_log().set(lines);
}

pub fn clear_log() {
    LOG.with_borrow_mut(|log| log.all.clear());
    shown_log().clear();
}

/// Copies the lines on the page.
pub fn copy_log() {
    let (count, text) = shown_log().with(|lines| (lines.len(), lines.iter().map(|l| format!("{} {}\n", l.time, l.text)).collect::<String>()))
        .unwrap_or_default();
    match ClipboardService::new().set_text(&text) {
        Ok(()) => toast(Notification::success(format!("Copied {count} lines")).with_key("copied")),
        Err(e) => problem(format!("Could not copy: {e}")),
    }
}

fn snapshot_logs(limit: usize) -> Vec<String> {
    LOG.with_borrow(|log| log.all.iter().skip(log.all.len().saturating_sub(limit))
        .map(|l| format!("{} {}", l.time, l.text)).collect())
}

/// Adds a line from any thread. Lines that arrive before the interface thread
/// gets to them share one update.
pub fn queue_log(line: String) {
    let mut pending = PENDING.lock().unwrap();
    pending.push(line);
    if pending.len() > 1 { return }
    drop(pending);
    on_ui(|ui| {
        let lines = std::mem::take(&mut *PENDING.lock().unwrap());
        if ui.job.with(|j| j.is_some()) {
            if let Some(last) = lines.iter().rev().find(|l| !l.trim().is_empty()) { ui.job_line.set(last.trim().to_string()); }
        }
        log(&lines.join("\n"));
    });
}

/// Puts the output in the log and returns its last line, which says why a job failed.
fn stream(reader: impl Read + Send + 'static, fonts: bool) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut last = String::new();
        read_stream(reader, |raw| {
            let Some(line) = clean_line(&raw) else { return };
            if !line.trim().is_empty() { last = line.trim().to_owned() }
            if let Some(status) = line.strip_prefix("[Fonts] ").filter(|_| fonts) {
                let status = status.to_owned();
                on_ui(move |ui| ui.font_status.set(status));
            }
            queue_log(line);
        });
        last
    })
}

/// The reason a job gave for failing, short enough for a message.
fn reason(code: i32, last: &[String]) -> String {
    // Errors come on the second stream. Scripts that print them on the first are also covered.
    let Some(line) = last.iter().rev().find(|l| !l.is_empty()) else { return format!("Exit code {code}.") };
    let line = ["[ERROR]", "[WARN]", "[Fonts]", "ERROR:", "error:"].iter().fold(line.as_str(), |l, tag| l.strip_prefix(tag).unwrap_or(l)).trim();
    let mut text: String = line.chars().take(200).collect();
    if text.len() < line.len() { text.push('…') }
    else if !text.ends_with(['.', '!', '?']) { text.push('.') }
    text
}

/// Shows the end of the newest start's log.
pub fn show_launch_log() {
    let profile = profile();
    let dir = log_dir(&profile);
    background(move || {
        let start = fs::read_to_string(dir.join("LATEST")).ok().map(|t| PathBuf::from(t.trim())).filter(|p| p.is_dir());
        let mut files: Vec<PathBuf> = match start {
            Some(start) => read_sorted_entries(&start).into_iter().map(|e| e.1).filter(|p| p.is_file()).collect(),
            None => Vec::new(),
        };
        files.push(dir.join("nuxapps-launch.log"));
        files.into_iter().filter_map(|path| {
            let bytes = fs::read(&path).ok()?;
            let text = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(65536)..]).into_owned();
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(120)..].join("\n");
            (!tail.trim().is_empty()).then(|| format!("== {} ==\n{tail}", path.display()))
        }).collect::<Vec<_>>()
    }, |_, parts| if parts.is_empty() { problem("No start has been logged yet.") } else { log(&parts.join("\n")) });
    open_page(Page::Activity);
}

// ---- terminal ----

fn shell_line(id: u64, raw: String) {
    on_ui(move |_| {
        if SHELL.with_borrow(|s| s.as_ref().map(|s| s.id)) != Some(id) { return }
        match parse_shell_marker(&raw) {
            Some(0) => {}
            Some(code) => log(&format!("[ERROR] exit {code}")),
            None => if let Some(line) = clean_line(&raw) { log(&line) },
        }
    });
}

fn start_shell(cwd: PathBuf) -> Result<(), String> {
    drop(SHELL.take());
    let mut cmd = stream_bash_command(&["--noprofile", "--norc"], false);
    cmd.current_dir(&cwd).env("PS1", "");
    let mut child = cmd.spawn().map_err(|e| format!("could not start shell: {e}"))?;
    let stdin = child.stdin.take().ok_or("shell stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("shell stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("shell stderr unavailable")?;
    let id = SHELL_SEQ.fetch_add(1, Ordering::Relaxed);
    SHELL.set(Some(ShellSession { id, cwd, child, stdin }));
    thread::spawn(move || {
        read_stream(stdout, |raw| shell_line(id, raw));
        on_ui(move |_| if SHELL.with_borrow(|s| s.as_ref().map(|s| s.id)) == Some(id) {
            drop(SHELL.take());
            log("[INFO] shell closed. The next command starts a new shell.");
        });
    });
    thread::spawn(move || read_stream(stderr, |raw| shell_line(id, raw)));
    Ok(())
}

pub fn run_command() {
    let cmd = ui().shell.get().trim().to_string();
    if cmd.is_empty() { return }
    // After the field has finished with Enter; it writes its text back.
    on_ui(|ui| ui.shell.set(String::new()));
    let profile = save_fields();
    log(&format!("$ {cmd}"));
    let cwd = [expand_path(&profile.repo_path), expand_path(&profile.home)].into_iter()
        .find(|p| p.is_dir()).unwrap_or_else(|| home_dir().into());
    let payload = format!("{cmd}\nprintf '\\n\\036__NUX_DONE__:%s\\036\\n' \"$?\"\n");
    let send = || SHELL.with_borrow_mut(|s| s.as_mut()
        .is_some_and(|s| s.cwd == cwd && s.stdin.write_all(payload.as_bytes()).and_then(|_| s.stdin.flush()).is_ok()));
    if send() { return }
    match start_shell(cwd.clone()) {
        Ok(()) => if !send() { log("[ERROR] shell is not responding") },
        Err(e) => log(&format!("[ERROR] {e}")),
    }
}

// ---- jobs ----

/// What to look at again after a job.
#[derive(Clone, Copy, Default)]
struct After { config: bool, shortcuts: bool, updates: bool, fonts: bool }

fn idle() -> bool {
    let running = ui().job.get();
    if let Some(job) = &running { toast(Notification::info(format!("{job} is still running.")).with_key("busy")); }
    running.is_none()
}

/// Runs a script with the profile's environment and shows its output.
fn run_job(profile: Profile, label: &str, script: String, after: After, finished: impl FnOnce(i32) + Send + 'static) {
    let ui = ui();
    let label = label.to_string();
    batch(|| {
        ui.job.set(Some(label.clone()));
        ui.job_line.set(String::new());
    });
    log(&format!("\n== {} ==", label.to_uppercase()));
    let started = Instant::now();
    let font_profiles = after.fonts.then(|| with_state(|s| s.profiles.clone()));
    thread::spawn(move || {
        let mut command = stream_bash_command(&["-c", &script], true);
        if let Some(profiles) = font_profiles {
            if let Err(err) = font_refresh_env(&mut command, &profiles) {
                command.env_remove("NUX_FONT_NOTIFY");
                queue_log(format!("[WARN] Live font refresh unavailable: {err}"));
            }
        } else if label != SUITE { apply_profile_env(&mut command, &profile); }
        // Its own group, so Stop reaches everything the script started.
        let mut last = Vec::new();
        let code = match command.process_group(0).spawn() {
            Ok(mut child) => {
                JOB_PID.store(child.id(), Ordering::SeqCst);
                let readers = [child.stdout.take().map(|r| stream(r, after.fonts)), child.stderr.take().map(|r| stream(r, false))];
                let status = child.wait();
                JOB_PID.store(0, Ordering::SeqCst);
                last.extend(readers.into_iter().flatten().filter_map(|reader| reader.join().ok()));
                status.ok().map_or(1, |s| s.code().unwrap_or(-1))
            }
            Err(e) => { queue_log(format!("[ERROR] could not start bash: {e}")); 127 }
        };
        if after.shortcuts && code == 0 { fix_entries(&profile).into_iter().for_each(queue_log) }
        queue_log(match code {
            0 => "[DONE] exit 0".into(),
            -1 => "[WARN] stopped".into(),
            _ if profile.kind == 0 && after.shortcuts =>
                format!("[WARN] installer exited {code} (often the missing Windows components shown in Check)."),
            _ => format!("[ERROR] exit {code}"),
        });
        let (status, missing, installed) = refresh_status(&profile);
        let seconds = started.elapsed().as_secs();
        let (title, text) = if code == 0 { (format!("{label} finished"), if seconds == 0 { String::new() } else { format!("It took {}.", span(seconds)) }) }
            else if code == -1 { (format!("{label} stopped"), String::new()) }
            else { (format!("{label} failed"), reason(code, &last)) };
        let quiet = seconds < 10;
        let (notify_title, notify_text) = (title.clone(), text.clone());
        on_ui(move |ui| {
            batch(|| {
                ui.job.set(None);
                if after.fonts && code != 0 { ui.font_status.set(text.clone()); }
                if code == 0 { ui.done.update(|n| *n += 1); }
            });
            let message = if text.is_empty() { title } else { format!("{title}. {text}") };
            let note = if code == 0 { Notification::success(message) } else { Notification::warning(message) };
            toast(note.with_action("Show output", || on_ui(|_| open_page(Page::Activity))));
            ui.change_install(profile.kind, |i| (i.status, i.repo_missing, i.ready) = (status, missing, installed));
            if ui.app.get() == profile.kind {
                if after.config { show_config(&profile, false) }
                show_network(&profile);
                if profile.kind == 1 { ui.shared.set_if_changed(shared_mode(&profile)); }
                if after.updates { check_status(&profile, true) }
                page_opened(ui.page.get());
            }
            finished(code);
        });
        if !quiet && !WINDOW_ACTIVE.load(Ordering::Relaxed) { system::notify(&notify_title, &notify_text) }
    });
}

/// Whether the window has the keyboard focus.
pub static WINDOW_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn span(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

pub fn stop_job() {
    let Some(job) = ui().job.get() else { return };
    confirm(ConfirmRequest::new(format!("Stop {job}?"), "Its programs are told to end now. A half-finished install can be continued later with Update or Install.")
        .with_accept_label("Stop").with_reject_label("Let it run").destructive(), || {
        let pid = JOB_PID.load(Ordering::SeqCst);
        if pid != 0 { let _ = command("kill").args(["-TERM", "--", &format!("-{pid}")]).status(); }
    });
}

fn repo_ready(profile: &Profile) -> bool {
    let ready = expand_path(&profile.repo_path).is_dir();
    if !ready { problem("Repository not found. Get it on the Apps page, or set its path on the Setup page.") }
    ready
}

const INSTALLER: After = After { config: true, shortcuts: true, updates: true, fonts: false };

pub fn update() {
    if !idle() { return }
    let p = save_fields();
    if repo_ready(&p) { run_job(p.clone(), "Update", update_command(&p), INSTALLER, |_| {}) }
}

/// After Effects is set to share Premiere Pro's Wine, and there is none to share.
fn nothing_to_share(profile: &Profile) -> bool {
    shared_mode(profile) && !shared_config(profile) && !ui().installs.get()[0].ready
}

pub fn install() {
    if !idle() { return }
    let p = save_fields();
    if repo_ready(&p) && nothing_to_share(&p) {
        let text = format!("Premiere Pro is not installed, so After Effects gets its own Wine in {}. To share one, cancel and install Premiere Pro first.", p.home);
        return confirm(ConfirmRequest::new("Install After Effects on its own?", text).with_accept_label("Install").with_reject_label("Cancel"), move || {
            if ui().app.get() != 1 { return }
            ui().fields.options.set(without_option(&p.install_options, "--shared"));
            install();
        });
    }
    if repo_ready(&p) { run_job(p.clone(), "Install", install_command(&p), INSTALLER, |_| {}) }
}

pub fn clone_repo() {
    if !idle() { return }
    let p = save_fields();
    let repo = expand_path(&p.repo_path);
    if repo.is_dir() { return log(&format!("[INFO] repository already exists: {}", repo.display())) }
    let parent = repo.parent().unwrap_or(Path::new("."));
    let script = format!("mkdir -p {} && git clone {} {}", shq(&parent.to_string_lossy()), shq(&p.repo_url), shq(&repo.to_string_lossy()));
    let kind = p.kind;
    let has_source = !p.source.trim().is_empty();
    run_job(p, &format!("Get {}", APP_NAMES[kind]), script, After { updates: true, ..After::default() }, move |code| {
        if code != 0 || ui().app.get() != kind { return }
        // With the editor already chosen there is nothing left to ask.
        if has_source { install() } else {
            open_page(Page::Setup);
            toast(Notification::info(format!("Choose your {} files here, then press Install.", EDITORS[kind])));
        }
    });
}

pub fn setup_both(share: bool) {
    if !idle() { return }
    let p = save_fields();
    match with_state(|s| suite_command(&s.profiles, share)) {
        Ok(script) => run_job(p, SUITE, script, After { config: true, ..After::default() }, |_| {}),
        Err(e) => problem(e),
    }
}

pub fn doctor() {
    if !idle() { return }
    let p = save_fields();
    let base = if p.kind == 0 { effective_home(&p, &read_config_values(&p)) } else { expand_path(&p.repo_path) };
    let script = base.join("scripts/doctor.sh");
    if !script.is_file() { return problem(format!("Check not found: {}", script.display())) }
    run_job(p, "Check", format!("bash {}", shq(&script.to_string_lossy())), After::default(), |_| {});
    open_page(Page::Activity);
}

pub fn fix_shortcuts() {
    if !idle() { return }
    let p = save_fields();
    log("\n== FIX SHORTCUTS ==");
    background(move || fix_entries(&p), |_, messages| {
        log(&messages.join("\n"));
        toast(Notification::success("The app menu entries are repaired."));
    });
}

pub fn switch_version(version: Version) {
    if !idle() { return }
    let p = save_fields();
    if !repo_ready(&p) { return }
    confirm(ConfirmRequest::new(format!("Switch to {}?", version.label), "The repository moves to this version and its installer runs.")
        .with_accept_label("Switch").with_reject_label("Cancel"),
        move || run_job(p.clone(), "Switch version", switch_version_command(&p, &version.reference), INSTALLER, |_| {}));
}

pub fn switch_latest() {
    if !idle() { return }
    let p = save_fields();
    if repo_ready(&p) { run_job(p.clone(), "Back to latest", switch_latest_command(&p), INSTALLER, |_| {}) }
}

pub fn choose_disk(path: String) {
    let disk = PathBuf::from(&path);
    if !disk.is_dir() { return problem(format!("Disk folder not found: {path}")) }
    let target = disk.join(APP_NAMES[ui().app.get()]).display().to_string();
    ui().fields.home.set(target.clone());
    log(&format!("[SAVED] install folder set to {target}"));
    if target.contains([' ', ':']) {
        log("[WARN] this path has a space or colon; PremiereNux notes that some features can fail (drop library).");
    }
    log("[INFO] click Install or Update to install there. The installer writes the new paths to the config file.");
    save_settings();
}

/// Saves the setup fields, and looks at the profile again when one changed.
pub fn save_settings() {
    let key = |p: &Profile| [&p.repo_path, &p.home, &p.ext_location, &p.icon_path, &p.install_options, &p.source].map(String::clone);
    let before = key(&profile());
    let p = save_fields();
    if key(&p) == before { return }
    show_network(&p);
    check_status(&p, true);
    page_opened(ui().page.get());
    toast(Notification::success("Saved").with_key("saved"));
}

// ---- editors ----

pub fn launch() {
    let p = save_fields();
    let kind = p.kind;
    if ui().running.get()[kind].is_some() { return toast(Notification::info(format!("{} is already open.", EDITORS[kind])).with_key("open")) }
    if ui().starting.get()[kind] || !idle() { return }
    match spawn_detached(&p) {
        Ok(()) => {
            log(&format!("[LAUNCH] starting {}{}", EDITORS[kind],
                if kind == 0 && !p.ext_location.trim().is_empty() { " with --ext-location" } else { "" }));
            ui().starting.update(|s| s[kind] = true);
            wake_monitor();
        }
        Err(e) => problem(format!("Launch failed: {e}")),
    }
}

fn not_starting(kind: usize) {
    on_ui(move |ui| if ui.starting.get()[kind] { ui.starting.update(|s| s[kind] = false) });
}

fn spawn_detached(profile: &Profile) -> Result<(), String> {
    let cfg = read_config_values(profile);
    let home = effective_home(profile, &cfg);
    let launcher = if profile.kind == 0 { home.join("scripts/launch_premiere.sh") }
        else { expand_path(&profile.repo_path).join("scripts/launch_ae.sh") };
    if !launcher.is_file() { return Err(format!("launcher not found: {}", launcher.display())) }
    let logs = effective_log_dir(profile.kind, &cfg, &home);
    fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
    let path = logs.join("nuxapps-launch.log");
    let out = fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| e.to_string())?;
    let from = out.metadata().map_or(0, |m| m.len());
    let mode = network_mode(&effective_prefix(profile, &cfg), profile.kind);
    let offline = mode == "offline";
    let mut cmd = command("nohup");
    cmd.arg(network_helper().map_err(|e| e.to_string())?).arg(mode).arg("bash").arg(launcher);
    if profile.kind == 0 && !profile.ext_location.trim().is_empty() {
        cmd.arg("--ext-location").arg(expand_path(&profile.ext_location));
    }
    apply_profile_env(&mut cmd, profile);
    let mut child = cmd.stdin(Stdio::null()).stderr(out.try_clone().map_err(|e| e.to_string())?)
        .stdout(out).spawn().map_err(|e| e.to_string())?;
    let kind = profile.kind;
    thread::spawn(move || {
        let status = child.wait();
        not_starting(kind);
        let Ok(status) = status else { return };
        if status.success() { return }
        // Premiere ends with 5 when it cannot reach Adobe to check the subscription.
        if kind == 0 && offline && status.code() == Some(5) {
            return on_ui(|_| needs_internet());
        }
        let detail = last_launch_detail(&path, from);
        let extra = if detail.is_empty() { String::new() } else { format!(" {detail}") };
        let text = if status.code() == Some(125) { format!("Network setup failed.{extra} See {}", path.display()) }
            else { format!("Launcher exited with {status}.{extra} See {}", path.display()) };
        on_ui(move |_| problem(text));
    });
    Ok(())
}

fn needs_internet() {
    let text = "Premiere Pro closed because it is offline and Adobe could not check the subscription. Turn its internet on, launch it and sign in.";
    log(&format!("[ERROR] {text}"));
    toast(Notification::error("Premiere Pro is offline. Adobe could not check the subscription.").with_key("offline").with_action("Turn internet on", || on_ui(|ui| {
        if ui.app.get() != 0 { select_app(0) }
        if ui.offline.get()[0] { toggle_network(false) }
    })));
}

pub fn kill_app() {
    if !idle() { return }
    let p = save_fields();
    let name = EDITORS[p.kind];
    confirm(ConfirmRequest::new(format!("Force {name} to close?"), "Changes since the last save are lost.")
        .with_accept_label("Force close").with_reject_label("Cancel").destructive(), move || {
        run_job(p.clone(), &format!("Close {name}"), kill_app_script(&p), After::default(), |_| wake_monitor());
    });
}

/// Removes an installed editor with everything its installer made.
pub fn uninstall() {
    if !idle() { return }
    let p = save_fields();
    let kind = p.kind;
    let profiles = with_state(|s| s.profiles.clone());
    let other = ui().installs.get()[1].ready;
    let both = kind == 0 && other && in_one_prefix(&profiles);
    if ui().running.get().iter().enumerate().any(|(k, on)| on.is_some() && (k == kind || both)) {
        return problem(if both { "Close both editors first.".into() } else { format!("Close {} first.", EDITORS[kind]) })
    }
    let script = match uninstall_command(&profiles, kind, other) { Ok(script) => script, Err(e) => return problem(e) };
    let name = if both { "Premiere Pro and After Effects" } else { EDITORS[kind] };
    let text = format!("{} Your projects and media stay. What you saved inside Wine is moved to your home folder first.",
        if both { "After Effects runs in the Wine of Premiere Pro, so it goes too. Both programs, their plug-ins, settings and caches are deleted." }
        else { "The program, its plug-ins, settings and cache are deleted." });
    confirm(ConfirmRequest::new(format!("Uninstall {name}?"), text)
        .with_accept_label("Uninstall").with_reject_label("Cancel").destructive(), move || {
        if ui().app.get() != kind || !idle() { return }
        run_job(p.clone(), &format!("Uninstall {name}"), script.clone(), After { config: true, updates: true, ..After::default() }, |_| {
            for profile in with_state(|s| s.profiles.clone()) { check_status(&profile, false) }
        });
    });
}

fn wake_monitor() {
    *MONITOR.0.lock().unwrap() = true;
    MONITOR.1.notify_all();
}

/// Watches the editors: often while one runs, rarely otherwise.
fn monitor() {
    let mut last = [None; 2];
    let mut looked = Instant::now();
    let mut asked = [None::<Instant>; 2];
    loop {
        let now = system::running(&last, looked.elapsed().as_secs_f32());
        looked = Instant::now();
        let changed = now != last;
        last = now;
        if changed || now.iter().any(Option::is_some) {
            on_ui(move |ui| {
                let app = ui.app.get();
                batch(|| {
                    ui.running.set_if_changed(now);
                    let starting = ui.starting.get();
                    let still = [0, 1].map(|i| starting[i] && now[i].is_none());
                    if still != starting { ui.starting.set(still) }
                    match now[app] {
                        Some(u) => ui.history.update(|h| {
                            if h.len() == HISTORY { h.remove(0); }
                            h.push((f64::from(u.memory_mb), f64::from(u.cpu)));
                        }),
                        None => { ui.history.set_if_changed(Vec::new()); }
                    }
                });
            });
        }
        let mut woken = MONITOR.0.lock().unwrap();
        if *woken { asked = [Some(Instant::now()); 2]; *woken = false }
        // Look closely for two minutes after a start or a stop.
        let close = asked[0].is_some_and(|at| at.elapsed() < Duration::from_secs(120));
        let wait = if now.iter().any(Option::is_some) || close { 2 } else { 6 };
        drop(MONITOR.1.wait_timeout(woken, Duration::from_secs(wait)).unwrap());
    }
}

pub fn toggle_network(tools: bool) {
    let p = profile();
    let prefix = effective_prefix(&p, &read_config_values(&p));
    let role = if tools { 2 } else { p.kind };
    let block = network_mode(&prefix, role) != "offline";
    let name = ["Premiere Pro", "After Effects", "Plug-in tools"][role];
    match network_helper().and_then(|_| set_network(&prefix, role, block)) {
        Ok(()) => {
            let text = format!("{name} internet {}. Close Wine apps before changing session mode.", if block { "off" } else { "on" });
            log(&format!("[SAVED] {text}"));
            toast(Notification::info(text).with_key("network"));
        }
        Err(e) => problem(format!("Cannot change network access for {name}: {e}")),
    }
    show_network(&p);
}

// ---- configuration ----

pub fn edit_config(key: &'static str, value: &str) {
    let kind = ui().app.get();
    let saved = read_config_values(&profile()).remove(key).filter(|v| !v.trim().is_empty());
    let Some(field) = ui().config.with(|c| c.iter().find(|f| f.def.key == key).cloned()) else { return };
    let count = EDITS.with_borrow_mut(|all| {
        let edits = all.entry(kind).or_default();
        // Back to what the file says: nothing to save.
        if field.same(value, saved.as_deref().unwrap_or(&field.default)) {
            edits.remove(key);
        } else {
            // A default is not written: the file then follows later versions.
            edits.insert(key.into(), if field.is_default(value) { String::new() } else { value.into() });
        }
        edits.len()
    });
    ui().edits.set_if_changed(count);
}

pub fn save_config() {
    let p = save_fields();
    let mut values = read_config_values(&p);
    let edits = EDITS.with_borrow(|e| e.get(&p.kind).cloned().unwrap_or_default());
    let home = edits.get(config_key_for_home(p.kind)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    values.extend(edits);
    match write_config_values(&p, &values) {
        Ok(path) => {
            if let Some(home) = home { ui().fields.home.set(home); }
            let p = save_fields();
            show_config(&p, false);
            show_network(&p);
            log(&format!("[SAVED] {}", path.display()));
            toast(Notification::success(format!("Saved. {} reads it on its next start.", EDITORS[p.kind])).with_key("saved"));
        }
        Err(e) => problem(e),
    }
}

pub fn reload_config() {
    let p = profile();
    show_config(&p, false);
    show_network(&p);
    log(&format!("[RELOADED] {}", p.config_path));
}

pub fn files_dropped(files: Vec<PathBuf>) {
    if files.is_empty() { return }
    let fonts = ui().page.get() == Page::Fonts;
    if files.iter().any(|p| is_font(p) || fonts && is_font_zip(p)) {
        return install_font_files(files)
    }
    unless_editor(files, |files| {
        open_page(Page::Plugins);
        let names = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy()).collect::<Vec<_>>().join(", ");
        confirm(ConfirmRequest::new(format!("Install in {}?", EDITORS[ui().app.get()]), names)
            .with_accept_label("Install").with_reject_label("Cancel"), move || install_plugins(files));
    });
}

/// Goes on with plug-in packages. An editor's own package goes to its installer instead.
fn unless_editor(files: Vec<PathBuf>, plugins: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    background(move || (files.iter().find_map(|f| Some((editor_package(f)?, f.clone()))), files), move |_, (editor, files)| match editor {
        None => plugins(files),
        Some((kind, _)) if files.len() > 1 => problem(format!("One of these is {} itself. Drop it alone, and the plug-ins after it is installed.", EDITORS[kind])),
        Some((kind, source)) => offer_editor(kind, &source),
    });
}

fn offer_editor(kind: usize, source: &Path) {
    let name = EDITORS[kind];
    if ui().installs.get()[kind].ready {
        return toast(Notification::info(format!("This is {name} itself, not a plug-in, and {name} is already installed.")).with_key("editor"))
    }
    select_app(kind);
    open_page(Page::Setup);
    ui().fields.source.set(source.display().to_string());
    save_settings();
    // Install asks by itself then.
    if !ui().install().repo_missing && nothing_to_share(&profile()) { return install() }
    let (title, accept, next): (_, _, fn()) = if ui().install().repo_missing { (format!("Install {name}?"), "Download and install", clone_repo) }
        else { (format!("Install {name}?"), "Install", install) };
    let file = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let text = if ui().install().repo_missing { format!("{file} is {name} itself. {} is downloaded first, then installs it to {}.", APP_NAMES[kind], profile().home) }
        else { format!("{file} is {name} itself, not a plug-in. It is installed to {}.", profile().home) };
    confirm(ConfirmRequest::new(title, text).with_accept_label(accept).with_reject_label("Cancel"), next);
}

// ---- Linux fonts ----

fn local_font_path(input: &str) -> Option<PathBuf> {
    let value = input.trim().trim_matches(['\'', '"']);
    if let Some(uri) = value.strip_prefix("file://") {
        return Some(PathBuf::from(system::percent_decoded(uri)));
    }
    let path = expand_path(value);
    (value.contains('/') || is_font(&path) || is_font_zip(&path)).then_some(path)
}

/// Takes whatever is in the font field: a name to search, a link or a file.
pub fn find_font() {
    let text = ui().font_family.get().trim().to_string();
    if text.is_empty() { return problem("Type a font name, or paste a link.") }
    if is_web_link(&text) { return install_font_link(&text, "the font") }
    if let Some(path) = local_font_path(&text) { return install_font_files(vec![path]) }
    search_font(text);
}

/// A pasted font link starts by itself. A typed one waits for Enter.
pub fn font_text_changed(before: &str, now: &str) {
    let new = inserted(before, now);
    if new == 0 || !is_font_link(now) { return }
    // A link pasted over a similar one changes only a few letters, so ask the clipboard too.
    let pasted = new > 3 || widget_clipboard().get_text().is_ok_and(|text| text.trim() == now.trim());
    if pasted { install_font_link(now.trim(), "the font") }
}

/// How many characters of `now` replaced or joined the text that was there.
fn inserted(before: &str, now: &str) -> usize {
    let same = before.chars().zip(now.chars()).take_while(|(a, b)| a == b).count();
    let (old, new) = (before.chars().count() - same, now.chars().count() - same);
    new - before.chars().rev().zip(now.chars().rev()).take(old.min(new)).take_while(|(a, b)| a == b).count()
}

fn search_font(query: String) {
    let seq = FONT_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let source = ui().font_source.get();
    ui().font_search.set(FontSearch::Running(query.clone()));
    let words = query.clone();
    background(move || search_fonts(source, &words), move |ui, result| {
        if FONT_SEQ.load(Ordering::Relaxed) != seq { return }
        match result {
            Ok((hits, silent)) => ui.font_search.set(FontSearch::Done(query, Rc::new(hits), silent)),
            Err(err) => {
                ui.font_search.set(FontSearch::None);
                problem(format!("The font search did not start: {err}"));
            }
        }
    });
}

/// Another site is chosen: search there for the same name.
pub fn choose_font_source(name: &'static str) {
    let ui = ui();
    ui.font_source.set(name);
    let query = match ui.font_search.get() { FontSearch::None => return, FontSearch::Running(q) | FontSearch::Done(q, ..) => q };
    search_font(query);
}

pub fn install_font_link(link: &str, name: &str) {
    if idle() { font_job(&format!("Install {name} for all users"), &["link", link]); }
}

fn font_job(label: &str, args: &[&str]) {
    ui().font_status.set(String::new());
    run_job(profile(), label, font_command(args), After { fonts: true, ..After::default() }, |_| {});
}

pub fn remove_font(font: &OwnFont) {
    let (folder, name) = (font.folder.clone(), font.name.clone());
    confirm(ConfirmRequest::new(format!("Remove {name}?"), "It is removed for all users of this computer. Projects that use it show another font.")
        .with_accept_label("Remove").with_reject_label("Cancel").destructive(), move || {
        if idle() { font_job(&format!("Remove {name}"), &["remove", &folder, &name]); }
    });
}

pub fn refresh_fonts() {
    if idle() { font_job("Refresh editor fonts", &["refresh"]); }
}

/// Keep system-wide installs separate from the selected editor's plug-ins.
pub fn install_font_files(files: Vec<PathBuf>) {
    if files.is_empty() || !idle() { return }
    // A ZIP on any other page belongs to the plug-in installer.
    let allow_zip = ui().page.get() == Page::Fonts;
    let mut args = vec!["files"];
    for file in &files {
        if !(is_font(file) || allow_zip && is_font_zip(file)) {
            return problem("Drop TTF, OTF or TTC files together. Use Fonts for font ZIPs and Plug-ins for plug-in packages.")
        }
        let Some(path) = file.to_str() else { return problem("Use UTF-8 filenames for fonts.") };
        args.push(path);
    }
    open_page(Page::Fonts);
    font_job("Font installation", &args);
}

// ---- plug-ins ----

pub fn scan_plugins(again: bool) {
    let ui = ui();
    let p = save_fields();
    show_network(&p);
    let seq = INVENTORY_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    if again { ui.plugin_status.set(String::new()); ui.inventory.set(None); }
    let kind = p.kind;
    background(move || collect_plugin_inventory(&effective_prefix(&p, &read_config_values(&p)), &p), move |ui, found| {
        if seq == INVENTORY_SEQ.load(Ordering::Relaxed) && ui.app.get() == kind { ui.inventory.set(Some(Rc::new(found))) }
    });
}

fn premiere_repo() -> PathBuf { with_state(|s| expand_path(&s.profiles[0].repo_path)) }

fn influx_tool(repo: &Path) -> Result<String, String> {
    let tool = repo.join("scripts/influx.py");
    if tool.is_file() { Ok(format!("python3 -IB {} --prefix \"$WINEPREFIX\"", shq(&tool.to_string_lossy()))) }
        else { Err("Update the PremiereNux repository for Influx.".into()) }
}

fn plugin_script(profile: &Profile) -> Result<String, String> {
    plugin_tool_path(profile).map(|t| format!("bash {}", shq(&t.to_string_lossy())))
        .ok_or_else(|| "install_plugin.sh not found. Run Install first.".into())
}

fn install_step(profile: &Profile, repo: &Path, source: &Path) -> Result<String, String> {
    let influx = source.file_name().is_some_and(|v| v.to_string_lossy().to_ascii_lowercase().starts_with("influx"))
        || source.join("InfluxAdobe.prm").is_file();
    if influx { Ok(format!("{} --install {}", influx_tool(repo)?, shq(&source.to_string_lossy()))) }
    else { Ok(plugin_install_command(profile, &plugin_script(profile)?, source)) }
}

fn plugin_steps(profile: &Profile, repo: &Path, sources: &[PathBuf]) -> Result<String, String> {
    let mut steps = Vec::new();
    for source in sources {
        if !source.exists() { return Err(format!("Plug-in source not found: {}", source.display())) }
        steps.push(install_step(profile, repo, source)?);
    }
    let script = if steps.len() == 1 { steps.remove(0) } else {
        let runs: String = steps.iter().zip(sources)
            .map(|(step, source)| format!("printf '\\n%s\\n' {}\n{step} || failed=1\n", shq(&format!("[RUN] {}", source.display())))).collect();
        format!("failed=0\n{runs}exit $failed")
    };
    Ok(script)
}

/// Installs plug-in packages one after another; a failure does not stop the rest.
pub fn install_plugins(sources: Vec<PathBuf>) {
    if sources.is_empty() || !idle() { return }
    let p = save_fields();
    let repo = premiere_repo();
    let label = if sources.len() == 1 { "Plug-in install".into() } else { format!("Install of {} plug-ins", sources.len()) };
    background(move || (plugin_steps(&p, &repo, &sources), p), move |_, (result, p)| {
        let script = match result { Ok(script) => script, Err(e) => return problem(e) };
        if !idle() { return }
        let kind = p.kind;
        run_job(p, &label, script, After::default(), move |code| {
            if code == 0 && ui().app.get() == kind { ui().plugin_path.set(String::new()) }
        });
    });
}

pub fn install_plugin() {
    let raw = ui().plugin_path.get().trim().to_string();
    if raw.is_empty() { return problem("Choose a plug-in package or folder first.") }
    let path = expand_path(&raw);
    if is_font(&path) { install_font_files(vec![path]) } else { unless_editor(vec![path], install_plugins) }
}

/// `name` is what the user sees, `item` the file or folder the tool removes.
pub fn remove_plugin(name: &str, item: &str) {
    if !idle() { return }
    let p = save_fields();
    let influx = item.eq_ignore_ascii_case("autokroma influx");
    let script = if influx { influx_tool(&premiere_repo()).map(|t| format!("{t} --remove")) }
        else { plugin_script(&p).map(|t| format!("{t} --remove {}", shq(item))) };
    match script {
        Ok(script) => confirm(ConfirmRequest::new(format!("Remove {name}?"), format!("The plug-in is removed from {}.", EDITORS[p.kind]))
            .with_accept_label("Remove").with_reject_label("Cancel").destructive(),
            move || run_job(p.clone(), "Plug-in removal", script, After::default(), |_| {})),
        Err(e) => problem(e),
    }
}

// ---- NuxLink ----

pub fn both_ready() -> bool { ui().installs.with(|all| all.iter().all(|i| i.ready)) }

pub fn look_at_nuxlink() {
    let profiles = with_state(|s| s.profiles.clone());
    let ready = both_ready();
    background(move || nuxlink::look(&profiles, ready), |ui, found| { ui.nuxlink.set_if_changed(Some(found)); });
}

fn nuxlink_job(label: &str, script: Result<String, String>) {
    if !idle() { return }
    // The panels and importers are files of the editors, which keep them open.
    if ui().running.get().iter().any(Option::is_some) { return problem("Close both editors first.") }
    match script {
        Ok(script) => run_job(save_fields(), label, script, After::default(), |_| look_at_nuxlink()),
        Err(e) => problem(e),
    }
}

/// Connects the panels, and with `effects` also shares the effects of separate installations.
pub fn connect_nuxlink(effects: bool) {
    let (broken, shared) = ui().nuxlink.with(|l| l.as_ref().map_or((false, false), |l| (l.link == nuxlink::Link::Broken, l.effects > 0)));
    // A repair brings the shared effects back too.
    nuxlink_job(nuxlink::NAME, with_state(|s| nuxlink::connect(&s.profiles, broken, effects || broken && shared)));
}

pub fn disconnect_nuxlink() {
    confirm(ConfirmRequest::new("Disconnect NuxLink?", "Both panels and shared effects are unlinked. Projects and renders stay, but Premiere Pro cannot find the renders until you connect again.")
        .with_accept_label("Disconnect").with_reject_label("Cancel").destructive(),
        || nuxlink_job("NuxLink removal", with_state(|s| nuxlink::disconnect(&s.profiles))));
}

fn install_influx(package: &str) { nuxlink_job("Influx install", with_state(|s| nuxlink::influx(&s.profiles, Some(package)))) }

pub fn remove_influx() {
    confirm(ConfirmRequest::new("Remove Influx?", "The importer is removed from both editors.")
        .with_accept_label("Remove").with_reject_label("Cancel").destructive(),
        || nuxlink_job("Influx removal", with_state(|s| nuxlink::influx(&s.profiles, None))));
}

fn blender_job(label: &str, option: &str) {
    if !idle() { return }
    match with_state(|s| nuxlink::blender_tool(&s.profiles)) {
        Ok(tool) => run_job(save_fields(), label, format!("python3 -IB {}{option}", shq(&tool.to_string_lossy())), After::default(), |_| look_at_nuxlink()),
        Err(e) => problem(e),
    }
}

pub fn add_to_blender() { blender_job("NuxLink for Blender", "") }

pub fn remove_from_blender() {
    confirm(ConfirmRequest::new("Remove NuxLink from Blender?", "Your Blender files and renders stay.")
        .with_accept_label("Remove").with_reject_label("Cancel").destructive(),
        || blender_job("NuxLink removal from Blender", " --remove"));
}

/// Starts Blender with sent clips.
pub fn open_in_blender(job: &str) {
    let tool = match with_state(|s| nuxlink::blender_tool(&s.profiles)) { Ok(tool) => tool, Err(e) => return problem(e) };
    let started = command("python3").arg("-IB").arg(tool).args(["--open", job]).process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match started {
        Ok(mut child) => {
            log("[OK] starting Blender with the clips");
            background(move || child.wait().is_ok_and(|s| s.success()), |_, fine| if !fine { problem("Blender stopped with an error.") });
        }
        Err(e) => problem(format!("Could not start Blender: {e}")),
    }
}

/// Starts a program of the Wine prefix. Reading the network state and starting
/// Wine happen on a worker.
fn start_program(name: String, exe: String, args: String) {
    let p = profile();
    let label = if name.is_empty() { exe.clone() } else { name };
    background(move || launch_prefix_program(&p, &exe, &args), move |ui, result| match result {
        Ok((exe, path)) => {
            log(&format!("[LAUNCH] started {} (log: {})", exe.display(), path.display()));
            ui.plugin_status.set(format!("Started {label}. Log: {}", path.display()));
            toast(Notification::info(format!("Started {label}")).with_key("program"));
        }
        Err(e) => {
            ui.plugin_status.set(format!("Could not start {label}: {e}"));
            problem(format!("Could not start {label}: {e}"));
        }
    });
}

pub fn launch_plugin(app: &PluginApp) { start_program(app.name.clone(), app.exe.clone(), app.args.clone()) }

pub fn run_program() {
    start_program(String::new(), ui().program.get().trim().to_string(), ui().program_args.get());
}

/// Keeps the License Fix repository link across restarts.
pub fn save_license_url() {
    let url = ui().license_url.get().trim().to_string();
    with_state(|s| if s.license_url != url { s.license_url = url.clone(); write_settings(s); });
}

/// The newest `.exe` in a folder, by change time.
fn newest_exe_in(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { continue }
        let when = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(b, _)| when >= *b) { best = Some((when, path)); }
    }
    best.map(|(_, path)| path)
}

/// Downloads the newest release `.exe` of the saved GitHub repository and runs
/// it in the current editor's prefix. The download has internet; the tool it
/// starts follows the plug-in tools' internet switch like any other program.
pub fn license_fix() {
    let url = ui().license_url.get().trim().to_string();
    if url.is_empty() {
        ui().license_status.set("Paste a GitHub repository link first.".into());
        return toast(Notification::info("Paste a GitHub repository link first.").with_key("license"));
    }
    let Some((owner, repo)) = github_owner_repo(&url) else {
        ui().license_status.set("That is not a GitHub repository link.".into());
        return toast(Notification::warning("Use a link like https://github.com/owner/repo.").with_key("license"));
    };
    if !idle() { return }
    let p = save_fields();
    save_license_url();
    let prefix = effective_prefix(&p, &read_config_values(&p));
    if !prefix.join("system.reg").is_file() {
        ui().license_status.set("Install the editor first.".into());
        return problem("Install the editor first, then run License Fix.");
    }
    let dest = prefix.join("drive_c/LicenseFix");
    let script = license_fix_script(&owner, &repo, &dest);
    ui().license_status.set(format!("Getting the latest tool from {owner}/{repo}…"));
    run_job(p, &format!("License Fix: {owner}/{repo}"), script, After::default(), move |code| {
        if code != 0 {
            return ui().license_status.set("Could not get the tool. See the activity page.".into());
        }
        match newest_exe_in(&dest) {
            Some(exe) => {
                let name = exe.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ui().license_status.set(format!("Downloaded {name}. Starting it…"));
                start_program("License Fix".into(), exe.to_string_lossy().into_owned(), String::new());
            }
            None => ui().license_status.set("Downloaded, but no program was found in it.".into()),
        }
    });
}

fn launch_prefix_program(profile: &Profile, program: &str, args: &str) -> Result<(PathBuf, PathBuf), String> {
    let exe = resolve_prefix_program(profile, program)?;
    let cfg = read_config_values(profile);
    let home = effective_home(profile, &cfg);
    let log_dir = effective_log_dir(profile.kind, &cfg, &home);
    let stamp = run_capture("date", &["+%Y%m%d-%H%M%S"], None).unwrap_or_else(|| "run".into());
    let log_path = log_dir.join(format!("run-{stamp}.log"));
    let mode = network_mode(&effective_prefix(profile, &cfg), network_role(&exe));
    let helper = network_helper().map_err(|e| e.to_string())?;
    fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    let mut out = fs::File::create(&log_path).map_err(|e| e.to_string())?;
    writeln!(&mut out, "{} ({mode})", exe.display()).map_err(|e| e.to_string())?;
    let wine = effective_runner(profile, &cfg, &home).join("wine");
    let mut cmd = command("nohup");
    cmd.arg(helper).arg(mode).arg(wine).arg(&exe).args(split_shell_words(args))
        .current_dir(exe.parent().unwrap_or(Path::new("/")));
    apply_profile_env(&mut cmd, profile);
    let mut child = cmd.stdin(Stdio::null()).stderr(out.try_clone().map_err(|e| e.to_string())?)
        .stdout(out).spawn().map_err(|e| format!("could not start program: {e}"))?;
    let _ = fs::write(log_path.with_extension("log.pid"), child.id().to_string());
    let path = log_path.clone();
    thread::spawn(move || {
        let Ok(status) = child.wait() else { return };
        if status.success() { return }
        let detail = last_launch_detail(&path, 0);
        let extra = if detail.is_empty() { String::new() } else { format!(" {detail}") };
        let text = if status.code() == Some(125) {
            format!("Network settings conflict.{extra} Close the running editor before changing its internet access.")
        } else { format!("Tool exited with an error.{extra}") };
        on_ui(move |ui| {
            ui.plugin_status.set(text.clone());
            problem(format!("{text} See {}", path.display()));
        });
    });
    Ok((exe, log_path))
}

pub fn uninstall_plugin_app(app: &PluginApp) {
    if !idle() { return }
    let p = profile();
    let name = if app.name.trim().is_empty() { "this app".to_string() } else { app.name.trim().to_string() };
    if app.uninstall.trim().is_empty() { return problem(format!("No uninstaller was found for {name}. Nothing was changed.")) }
    let exe = match resolve_prefix_program(&p, app.uninstall.trim()) {
        Ok(exe) => exe,
        Err(e) => return problem(format!("Could not uninstall {name}: {e}")),
    };
    let helper = match network_helper() { Ok(h) => h, Err(e) => return problem(format!("Network helper: {e}")) };
    let mode = network_mode(&effective_prefix(&p, &read_config_values(&p)), network_role(&exe));
    let args = split_shell_words(&app.uninstall_args).iter().map(|a| shq(a)).collect::<Vec<_>>().join(" ");
    let program = shq(&exe.to_string_lossy());
    let script = format!(
        "set -u; export PATH=\"$WINE_BIN_DIR:$PATH\"; wine_bin=\"$WINE_BIN_DIR/wine\"; [ -x \"$wine_bin\" ] || wine_bin=wine; cd {} || exit 1; printf 'Uninstaller: %s\\n' {program}; {} {mode} \"$wine_bin\" {program} {args} 2>&1",
        shq(&exe.parent().unwrap_or(Path::new("/")).to_string_lossy()), shq(&helper.to_string_lossy()));
    confirm(ConfirmRequest::new(format!("Uninstall {name}?"), "Its own uninstaller opens and does the rest.")
        .with_accept_label("Uninstall").with_reject_label("Cancel").destructive(), move || {
        ui().plugin_status.set(format!("Running the uninstaller for {name}…"));
        run_job(p, &format!("Uninstall {name}"), script, After::default(), move |code| ui().plugin_status.set(
            if code == 0 { format!("Uninstaller for {name} finished. Refresh if files remain.") }
            else { format!("Uninstaller for {name} exited with code {code}. The activity page has the output.") }));
    });
}

// ---- files ----

/// What the file dialog fills in.
#[derive(Clone, Copy, PartialEq)]
pub enum Pick { Source, SourceFolder, Plugin, PluginFolder, Influx, Fonts }

pub fn pick(what: Pick) {
    let kind = ui().app.get();
    background(move || {
        let mut dialog = command("zenity");
        dialog.args(["--file-selection", "--title=NuxApps"]);
        match what {
            Pick::Source => { dialog.arg(if kind == 1 { "--file-filter=*.zip *.ZIP" } else { "--file-filter=*.zip *.ZIP *.exe *.EXE" }); }
            Pick::SourceFolder | Pick::PluginFolder => { dialog.arg("--directory"); }
            Pick::Influx => { dialog.arg("--file-filter=*.zip *.ZIP *.7z *.rar *.exe"); }
            Pick::Fonts => { dialog.args(["--multiple", "--separator=\n", "--file-filter=*.ttf *.TTF *.otf *.OTF *.ttc *.TTC *.zip *.ZIP"]); }
            Pick::Plugin => {}
        }
        dialog.output()
    }, move |ui, result| match result {
        Ok(out) if out.status.success() && (what == Pick::Fonts || ui.app.get() == kind) => {
            let path = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            match what {
                Pick::Source | Pick::SourceFolder => { ui.fields.source.set(path); save_fields(); }
                Pick::Plugin | Pick::PluginFolder => ui.plugin_path.set(path),
                Pick::Influx => install_influx(&path),
                Pick::Fonts => install_font_files(path.lines().map(PathBuf::from).collect()),
            }
        }
        Err(e) => problem(format!("The file dialog (zenity) did not start: {e}. Paste a path instead.")),
        _ => {}
    });
}

pub fn open_folder(path: &str) {
    let folder = expand_path(path);
    if let Err(e) = fs::create_dir_all(&folder) { return problem(format!("Could not create folder {}: {e}", folder.display())) }
    match open_with_desktop(folder.as_os_str()) {
        Ok(()) => log(&format!("[OK] opened folder: {}", folder.display())),
        Err(e) => problem(format!("Could not open {}: {e}", folder.display())),
    }
}

pub fn open_link(url: &str) { if let Err(e) = open_with_desktop(url.as_ref()) { problem(format!("Could not open the browser: {e}")) } }

fn open_with_desktop(what: &std::ffi::OsStr) -> std::io::Result<()> {
    let mut child = command("xdg-open").arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}

pub fn report_bug() {
    if !idle() { return }
    let p = save_fields();
    let name = APP_NAMES[p.kind];
    let lines = snapshot_logs(120);
    ui().job.set(Some("Bug report".into()));
    log("\n== AUTO BUG REPORT ==\n[INFO] collecting system info, repository status, doctor output, and logs...");
    background(move || {
        let report = build_bug_report(&p, name, &lines);
        let dir = PathBuf::from(home_dir()).join(".local/share/nuxapps/bug-reports");
        let stamp = run_capture("date", &["+%Y%m%d-%H%M%S"], None).unwrap_or_else(|| "report".into());
        let path = dir.join(format!("bug-report-{stamp}.md"));
        queue_log(match fs::create_dir_all(&dir).and_then(|_| fs::write(&path, &report)) {
            Ok(()) => format!("[OK] bug report saved: {}", path.display()),
            Err(e) => format!("[ERROR] could not save bug report: {e}"),
        });
        let base = p.repo_url.trim_end_matches('/').trim_end_matches(".git");
        let url = format!("{base}/issues/new?title={}&body={}", url_encode(&format!("Bug report: {name}")), url_encode(&truncate_text(&report, 4000)));
        queue_log(match open_with_desktop(url.as_ref()) {
            Ok(()) => "[INFO] opened the GitHub issue page with the report.".into(),
            Err(e) => format!("[WARN] could not open the browser: {e}. Report file: {}", path.display()),
        });
    }, |ui, ()| ui.job.set(None));
}

// ---- appearance ----

pub fn change_look(change: impl FnOnce(&mut Look)) {
    let mut look = ui().look.get();
    change(&mut look);
    ui().look.set_if_changed(look);
    with_state(|s| if s.look != look { s.look = look; write_settings(s) });
    theme::apply();
}

/// Reads the desktop's dark mode, accent and wallpaper, and follows them.
pub fn refresh_desktop() {
    background(|| {
        let desktop = system::desktop();
        let colors = desktop.wallpaper.as_deref().map(system::picture_colors).unwrap_or_default();
        (desktop, colors)
    }, |ui, (desktop, colors)| {
        theme::set_desktop(desktop.dark, desktop.accent);
        ui.wallpaper.set_if_changed(colors);
        theme::apply();
    });
}

/// Whether the window may close now. While a job runs it asks first.
pub fn may_close() -> bool {
    save_fields();
    let Some(job) = ui().job.get() else { return true };
    confirm(ConfirmRequest::new(format!("{job} is still running"), "Closing NuxApps stops it.")
        .with_accept_label("Close anyway").with_reject_label("Keep open").destructive(), || {
        let pid = JOB_PID.load(Ordering::SeqCst);
        if pid != 0 { let _ = command("kill").args(["-TERM", "--", &format!("-{pid}")]).status(); }
        if let Some(handle) = HANDLE.get() { let _ = handle.post(|ctx| ctx.request_exit()); }
    });
    false
}

pub fn on_main(f: impl FnOnce(&mut dyn MainContext) + Send + 'static) {
    if let Some(handle) = HANDLE.get() { let _ = handle.post(f); }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_job_tells_its_own_reason() {
        let lines = |out: &str, err: &str| [out.to_owned(), err.to_owned()];
        assert_eq!(reason(1, &lines("Looking for Foo on DaFont", "Could not download Foo. Check the name.")), "Could not download Foo. Check the name.");
        assert_eq!(reason(1, &lines("x", "error: not enough free space")), "not enough free space.");
        assert_eq!(reason(1, &lines("[ERROR] no Wine runner", "")), "no Wine runner.");
        assert_eq!(reason(7, &lines("", "")), "Exit code 7.");
        assert_eq!(reason(1, &lines("", &"ğ".repeat(300))), format!("{}…", "ğ".repeat(200)));
    }

    #[test]
    fn local_font_paths_do_not_go_to_download_sites() {
        let path = PathBuf::from("/home/user/İndirilenler/My Font.ttf");
        assert!(!is_web_link("/home/user/www.ttf") && !is_web_link("file:///home/user/a.ttf") && !is_web_link("Open Sans"));
        assert_eq!(local_font_path("file:///home/user/%C4%B0ndirilenler/My%20Font.ttf"), Some(path.clone()));
        assert_eq!(local_font_path("'/home/user/İndirilenler/My Font.ttf'"), Some(path));
        assert_eq!(local_font_path("Open Sans"), None);
    }

    #[test]
    fn a_paste_is_told_from_typing() {
        let (long, short) = ("https://www.fontspace.com/lemon-milk-font-f44669", "https://font.download/font/lemon-milk");
        assert_eq!(inserted("", short), short.len());
        assert!(inserted(long, short) > 3 && inserted(short, long) > 3);
        assert_eq!(inserted("a.fon", "a.font"), 1);
        assert_eq!(inserted("aa", "aaa"), 1);
        assert_eq!(inserted("a.fontx", "a.font"), 0);
        assert_eq!(inserted("https://www.dafont.com/a.font", "https://www.dafont.com/b.font"), 1);
    }
}
