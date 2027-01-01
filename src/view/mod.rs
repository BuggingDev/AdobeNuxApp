//! The window: title bar, navigation, the page on show, the running job.
//!
//! A page is built when it opens and dropped when it closes, so only one page
//! uses memory. Everything moves through one [`Stage`] per page; nothing
//! animates at rest, so an idle window draws no frames.

mod activity;
mod config;
mod fonts;
mod home;
mod nuxlink;
mod plugins;
mod settings;
mod setup;

use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;

use iron_engine_ui::core::keyboard::{KeyChord, KeyCode};
use iron_engine_ui::core::window_control::window_chrome;
use iron_engine_ui::design::app_style::{FillRole, StyleOverride};
use iron_engine_ui::design::tokens::CornerRole;
use iron_engine_ui::design::tokens::shape::ShapeCorner;
use iron_engine_ui::design::ColorRole;
use iron_engine_ui::layout::{AlignItems, FlexWrap};
use iron_engine_ui::prelude::motion::*;
use iron_engine_ui::prelude::*;
use iron_engine_ui::widgets::command_palette::Command;
use iron_engine_ui::widgets::image::ImageSet;

use crate::app::{self, EDITORS, Page, ui};
use crate::icons;

const FULL: CssValue = CssValue::Percent(100.0);

pub const PICTURES: [&[u8]; 2] = [include_bytes!("../../assets/premiere-pro.png"), include_bytes!("../../assets/after-effects.png")];
/// The app's icon in the widths it is shown at, so none is scaled down far.
const APP_ICON: [(u32, &[u8]); 3] = [(28, include_bytes!("../../assets/nuxapps-28.png")),
    (56, include_bytes!("../../assets/nuxapps-56.png")), (160, include_bytes!("../../assets/nuxapps-160.png"))];

pub fn app_icon(size: f32) -> Md3Image {
    let set = APP_ICON.iter().fold(ImageSet::new(), |set, (width, png)| set.with_width(*width, ImageSource::png(*png)));
    Md3Image::with_sources(set).with_size(size, size).decorative()
}

// ---- building blocks ----

pub fn text(value: impl Into<Prop<String>>, role: TypeRole) -> Md3Text { Md3Text::new(value).with_role(role) }

pub fn muted(value: impl Into<Prop<String>>, role: TypeRole) -> Md3Text {
    text(value, role).with_color_role(ColorRole::OnSurfaceVariant)
}

/// One line that ends in "…" instead of pushing its neighbors out.
pub fn line(value: impl Into<Prop<String>>, role: TypeRole) -> Md3Text {
    text(value, role).with_overflow(TextOverflow::Ellipsis).with_max_lines(1)
}

pub fn icon(path: &'static str, role: ColorRole, size: f32) -> Md3Icon {
    Md3Icon::new(path, Default::default(), size).with_color_role(role)
}

pub fn col(gap: f32) -> FlexContainer {
    let mut c = FlexContainer::col();
    c.style = c.style.with_gap(gap);
    c
}

pub fn row(gap: f32) -> FlexContainer {
    let mut c = FlexContainer::row();
    c.style = c.style.with_gap(gap).with_align_items(AlignItems::Center);
    c
}

/// A row whose items go to the next line when they do not fit.
pub fn wrap(gap: f32) -> FlexContainer {
    let mut c = row(gap);
    c.style = c.style.with_wrap(FlexWrap::Wrap);
    c
}

/// Takes the free width of its row, and may get narrower than its content.
pub fn grow(mut c: FlexContainer) -> FlexContainer {
    c.style = c.style.with_flex_grow(1.0).with_flex_basis(CssValue::Dp(0.0));
    c.style.min_width = CssValue::Dp(0.0);
    c
}

/// Takes the free width of a [`wrap`], and moves to its own line below `width`.
pub fn share(mut c: FlexContainer, width: f32) -> FlexContainer {
    c.style = c.style.with_flex_grow(1.0).with_flex_basis(CssValue::Dp(width));
    c.style.min_width = CssValue::Dp(0.0);
    c
}

pub fn spacer() -> FlexContainer { grow(FlexContainer::row()) }

pub fn button(label: impl Into<Prop<String>>, path: &'static str, variant: ButtonVariant, act: impl Fn() + 'static) -> Md3Button {
    Md3Button::new(label, variant).with_icon(path).with_on_click(act)
}

/// Off while a job runs.
pub fn job_button(label: impl Into<Prop<String>>, path: &'static str, variant: ButtonVariant, act: impl Fn() + 'static) -> Md3Button {
    button(label, path, variant, act).with_disabled(Prop::derived(|| ui().job.with(|j| j.is_some())))
}

/// Also off while its field is empty.
pub fn field_button(label: &str, path: &'static str, variant: ButtonVariant, value: Signal<String>, act: impl Fn() + 'static) -> Md3Button {
    button(label, path, variant, act).with_disabled(Prop::derived(move || ui().job.with(|j| j.is_some()) || value.with(|v| v.trim().is_empty())))
}

/// As wide as its place, not the 320 dp of a form.
pub fn wide(field: Md3TextField) -> Md3TextField { field.with_max_width(4000.0) }

pub fn field(label: &str, value: Signal<String>) -> Md3TextField { wide(Md3TextField::new(label)).with_value(value) }

/// A field that saves the setup when it is left.
pub fn setup_field(label: &str, value: Signal<String>) -> Md3TextField {
    field(label, value).with_on_blur(app::save_settings)
}

pub fn card(fill: FillRole) -> Md3Card {
    Md3Card::new(CardVariant::Filled)
        .with_style(StyleOverride::NONE.fill(fill).corner(CornerRole::ExtraLarge))
        .with_hover_lift(false)
        .with_padding(20.0)
        .with_gap(12.0)
}

/// Icon in a tinted circle, title and a line about it.
pub fn heading(path: &'static str, title: &str, about: impl Into<Prop<String>>) -> FlexContainer {
    row(14.0).with_child(badge(path)).with_child(grow(col(2.0))
        .with_child(text(title.to_string(), TypeRole::TitleMedium).with_heading_level(2))
        .with_child(muted(about, TypeRole::BodySmall)))
}

pub fn badge(path: &'static str) -> Md3Card {
    let style = FlexDivStyle::center().with_width(CssValue::Dp(40.0)).with_height(CssValue::Dp(40.0)).with_flex_shrink(0.0);
    Md3Card::new(CardVariant::Filled)
        .with_style(StyleOverride::NONE.fill(FillRole::SecondaryContainer).corner(CornerRole::Full))
        .with_hover_lift(false).with_layout_style(style)
        .with_child(icon(path, ColorRole::OnSecondaryContainer, 22.0))
}

/// Cards side by side, on as many lines as the width needs.
pub fn grid() -> FlexContainer {
    let mut c = wrap(16.0);
    c.style = c.style.with_align_items(AlignItems::Stretch).with_width(FULL);
    c
}

/// Lets a card share its line of a [`grid`] but not get narrower than `width`.
pub fn cell(width: f32) -> FlexDivStyle {
    FlexDivStyle::col().with_flex_grow(1.0).with_flex_basis(CssValue::Dp(width))
}

/// Fills a part of a [`grid`] that is already sized by [`cell`].
pub fn inside() -> FlexDivStyle { full().with_flex_grow(1.0).with_padding_all(20.0).with_gap(12.0) }

/// The entrance of a page: each part fades in and rises, a moment after the one before.
pub struct Stage { scope: MotionScope, count: Cell<usize> }

impl Stage {
    pub fn new() -> Self { Self { scope: MotionScope::new(), count: Cell::new(0) } }

    pub fn enter(&self, style: FlexDivStyle, content: impl Widget + 'static) -> Md3Animated {
        let index = self.count.get();
        self.count.set(index + 1);
        // Parts far down the page do not keep the reader waiting.
        let delay = index.min(9) as f32 * 0.035;
        let props = MotionProps::new();
        self.scope.add(props.opacity.from_to(0.0, 1.0).with_duration(0.22).with_delay(delay).with_ease(Ease::cubic_out()));
        self.scope.add(props.y.from_to(36.0, 0.0).with_duration(0.55).with_delay(delay).with_ease(Ease::spring(SpringPreset::DefaultSpatial)));
        // No scaling: it would draw every text at each size on the way and keep them all (30 MB).
        Md3Animated::new(props, content).with_layout_style(style)
    }

    /// The page around its parts.
    pub fn page(self, content: FlexContainer) -> Box<dyn Widget> {
        Box::new(self.scope.view(content).with_layout_style(filling()))
    }

    /// A page that scrolls, with its title.
    pub fn scrolling(self, title: &str, about: impl Into<Prop<String>>, actions: Vec<Box<dyn Widget>>, parts: impl FnOnce(&Stage, &mut FlexContainer)) -> Box<dyn Widget> {
        let mut content = col(16.0);
        content.style = content.style.with_padding(12.0, 28.0, 28.0, 12.0).with_width(FULL);
        content.style.max_width = CssValue::Dp(1180.0);
        content.add_child(self.enter(FlexDivStyle::col().with_width(FULL), title_row(title, about, actions)));
        parts(&self, &mut content);
        let mut center = FlexContainer::col();
        center.style = center.style.with_width(FULL).with_align_items(AlignItems::Center);
        self.page(FlexContainer::new(filling()).with_child(Md3ScrollView::new(center.with_child(content))))
    }
}

pub fn title_row(title: &str, about: impl Into<Prop<String>>, actions: Vec<Box<dyn Widget>>) -> FlexContainer {
    let words = share(col(2.0), 260.0)
        .with_child(text(title.to_string(), TypeRole::HeadlineMedium).with_heading_level(1))
        .with_child(muted(about, TypeRole::BodyMedium));
    let mut out = wrap(12.0).with_child(words);
    for action in actions { out.add_child_box(action) }
    out
}

/// Which editor the page is about.
pub fn editor_switch() -> Box<dyn Widget> {
    let editors = EDITORS.iter().map(|name| SegmentedButtonSegment::new(*name)).collect();
    match Md3SegmentedButton::new("Editor", editors, SegmentedButtonMode::Single) {
        Ok(switch) => Box::new(switch
            .with_selected_indices(Prop::derived(|| vec![ui().app.get()]))
            .with_on_change(|s| if let Some(i) = s.first() { app::select_app(*i) })),
        Err(_) => Box::new(FlexContainer::row()),
    }
}

pub fn filling() -> FlexDivStyle {
    let mut style = FlexDivStyle::col().with_width(FULL).with_flex_grow(1.0).with_flex_basis(CssValue::Dp(0.0));
    style.min_height = CssValue::Dp(0.0);
    style
}

pub fn full() -> FlexDivStyle { FlexDivStyle::col().with_width(FULL) }

/// Nothing to show yet, or a wait.
pub fn note(path: &'static str, title: &str, about: &str) -> FlexContainer {
    let mut c = col(8.0);
    c.style = c.style.with_align_items(AlignItems::Center).with_padding_all(24.0).with_width(FULL);
    c.with_child(icon(path, ColorRole::Primary, 40.0))
        .with_child(text(title.to_string(), TypeRole::TitleMedium))
        .with_child(muted(about.to_string(), TypeRole::BodyMedium).with_align(TextAlign::Center))
}

pub fn waiting(label: &str) -> FlexContainer {
    let mut c = col(12.0);
    c.style = c.style.with_align_items(AlignItems::Center).with_padding_all(24.0).with_width(FULL);
    c.with_child(Md3LoadingIndicator::new(label)).with_child(muted(label.to_string(), TypeRole::BodyMedium))
}

// ---- the window ----

fn page_view(page: Page) -> Box<dyn Widget> {
    match page {
        Page::Home => home::build(),
        Page::Plugins => plugins::build(),
        Page::Fonts => fonts::build(),
        Page::NuxLink => nuxlink::build(),
        Page::Activity => activity::build(),
        Page::Config => config::build(),
        Page::Setup => setup::build(),
        Page::Settings => settings::build(),
    }
}

const PAGES: [(&str, &str, &str); Page::ALL.len()] = [
    ("Apps", icons::APPS, icons::APPS_FILL),
    ("Plug-ins", icons::EXTENSION, icons::EXTENSION_FILL),
    ("Fonts", icons::FONT_DOWNLOAD, icons::FONT_DOWNLOAD_FILL),
    ("NuxLink", icons::LINK, icons::LINK),
    ("Activity", icons::TERMINAL, icons::TERMINAL_FILL),
    ("Options", icons::TUNE, icons::TUNE),
    ("Setup", icons::DEPLOYED_CODE, icons::DEPLOYED_CODE_FILL),
    ("Settings", icons::SETTINGS, icons::SETTINGS_FILL),
];

/// How many programs have an update, NuxApps included.
pub fn updates_waiting() -> usize {
    ui().installs.with(|all| all.iter().filter(|i| i.ready && i.updates.available).count()) + usize::from(ui().own_updates.with(|u| u.available))
}

/// The side menu. Its button leaves only the icons, for narrow windows.
fn rail() -> Box<dyn Widget> {
    let mut items: Vec<_> = PAGES.iter().map(|(name, off, on)| NavDestination::new(*name, off).with_selected_icon(on)).collect();
    let waiting = updates_waiting();
    if waiting > 0 { items[0] = items[0].clone().with_badge(BadgeContent::Count(waiting as u32)) }
    let selected = Page::ALL.iter().position(|p| *p == ui().page.get_untracked()).unwrap_or(0);
    Box::new(Md3NavigationRail::new("Pages", items).with_selected(selected).with_on_selected(|i| app::go(Page::ALL[i]))
        .with_menu_button(true).with_expanded(!ui().look.get_untracked().small_menu)
        .with_on_expanded_change(|wide| app::change_look(|l| l.small_menu = !wide)))
}

thread_local! {
    /// Opens the command palette.
    static PALETTE: RefCell<Option<ModalController>> = const { RefCell::new(None) };
}

fn title_bar() -> Md3TitleBar {
    let bar = Md3TitleBar::new("NuxApps").with_height(56.0)
        .with_leading(FlexContainer::new(FlexDivStyle::row().with_padding(0.0, 0.0, 0.0, 16.0)).with_child(app_icon(28.0)))
        .with_center(Md3Button::new("Search and commands", ButtonVariant::Tonal).with_icon(icons::SEARCH)
            .with_tooltip_shortcut("Search and commands", "Ctrl+K")
            .with_on_click(|| PALETTE.with_borrow(|p| if let Some(p) = p { p.open() })));
    bar
        .with_trailing(DynamicView::new(|| crate::theme::is_dark(&ui().look.get()), |dark| {
            let path = if *dark { icons::LIGHT_MODE } else { icons::DARK_MODE };
            let next = if *dark { 1 } else { 2 };
            vec![Box::new(Md3IconMotion::new(Md3IconButton::new(path, "Light or dark").with_tooltip("Light or dark")
                .with_on_click(move || app::change_look(|l| l.mode = next)), IconEffect::Wiggle))]
        }))
}

/// The bar of the running job: it rises when one starts.
fn job_bar() -> DynamicView<Option<String>> {
    DynamicView::new(|| ui().job.get(), |job| {
        let Some(job) = job else { return Vec::new() };
        let stage = Stage::new();
        let content = card(FillRole::SecondaryContainer).with_padding(14.0).with_gap(10.0)
            .with_layout_style(full().with_padding_all(14.0).with_gap(10.0))
            .with_child(row(12.0)
                .with_child(Md3LoadingIndicator::new("Working"))
                .with_child(grow(col(0.0))
                    .with_child(line(job.clone(), TypeRole::TitleSmall).with_color_role(ColorRole::OnSecondaryContainer))
                    .with_child(line(ui().job_line, TypeRole::BodySmall).with_color_role(ColorRole::OnSecondaryContainer)))
                .with_child(button("Output", icons::TERMINAL, ButtonVariant::Text, || app::open_page(Page::Activity)))
                .with_child(button("Stop", icons::STOP_CIRCLE, ButtonVariant::Text, app::stop_job)))
            .with_child(Md3LinearProgressIndicator::indeterminate("Progress").with_wavy(true));
        let part = stage.enter(full(), content);
        let mut around = FlexContainer::col().with_child(part);
        around.style = around.style.with_width(FULL).with_padding(0.0, 28.0, 14.0, 12.0);
        vec![Box::new(stage.scope.view(around).with_layout_style(full()))]
    })
}

fn commands() -> CommandRegistry {
    let registry = CommandRegistry::new();
    let add = |id: &str, title: &str, section: &str, path: &'static str, key: Option<KeyChord>, run: fn()| {
        let mut command = Command::new(id, title).with_section(section).with_icon(path).with_on_run(run);
        if let Some(key) = key { command = command.with_shortcut(key) }
        let _ = registry.register(command);
    };
    let ctrl = |key: KeyCode| Some(KeyChord { key, ctrl: true, shift: false, alt: false });
    let alt = |key: KeyCode| Some(KeyChord { key, ctrl: false, shift: false, alt: true });
    const GO: &str = "Go to";
    add("home", "Apps", GO, icons::APPS, alt(KeyCode::Digit1), || app::open_page(Page::Home));
    add("plugins", "Plug-ins", GO, icons::EXTENSION, alt(KeyCode::Digit2), || app::open_page(Page::Plugins));
    add("nuxlink", "NuxLink", GO, icons::LINK, alt(KeyCode::Digit3), || app::open_page(Page::NuxLink));
    add("activity", "Activity", GO, icons::TERMINAL, alt(KeyCode::Digit4), || app::open_page(Page::Activity));
    add("options", "Options", GO, icons::TUNE, alt(KeyCode::Digit5), || app::open_page(Page::Config));
    add("setup", "Setup", GO, icons::DEPLOYED_CODE, alt(KeyCode::Digit6), || app::open_page(Page::Setup));
    add("settings", "Settings", GO, icons::SETTINGS, alt(KeyCode::Digit7), || app::open_page(Page::Settings));
    add("fonts", "Fonts", GO, icons::FONT_DOWNLOAD, alt(KeyCode::Digit8), || app::open_page(Page::Fonts));
    const EDITOR: &str = "Editor";
    add("launch", "Launch the editor", EDITOR, icons::PLAY_ARROW, ctrl(KeyCode::Enter), app::launch);
    add("switch", "Switch between Premiere Pro and After Effects", EDITOR, icons::SWAP_HORIZ, ctrl(KeyCode::E), || app::select_app(1 - ui().app.get()));
    add("close", "Force the editor to close", EDITOR, icons::STOP_CIRCLE, None, app::kill_app);
    add("launch-log", "Show the log of the last start", EDITOR, icons::DESCRIPTION, None, app::show_launch_log);
    add("network", "Turn the editor's internet on or off", EDITOR, icons::WIFI, None, || app::toggle_network(false));
    const CARE: &str = "Install and care";
    add("update", "Update", CARE, icons::UPDATE, ctrl(KeyCode::U), app::update);
    add("update-nuxapps", "Update NuxApps", CARE, icons::UPDATE, None, app::update_own);
    add("check-updates", "Look for updates", CARE, icons::REFRESH, None, app::check_updates_now);
    add("check", "Check the installation", CARE, icons::STETHOSCOPE, ctrl(KeyCode::D), app::doctor);
    add("shortcuts", "Repair the app menu entries", CARE, icons::BUILD, None, app::fix_shortcuts);
    add("clean", "Clean old start logs", CARE, icons::CLEANING_SERVICES, None, app::clean_logs);
    add("report", "Report a bug", CARE, icons::BUG_REPORT, None, app::report_bug);
    add("stop", "Stop the running job", CARE, icons::STOP, None, app::stop_job);
    const LOOK: &str = "Look";
    add("dark", "Dark", LOOK, icons::DARK_MODE, None, || app::change_look(|l| l.mode = 2));
    add("light", "Light", LOOK, icons::LIGHT_MODE, None, || app::change_look(|l| l.mode = 1));
    add("auto", "Follow the desktop", LOOK, icons::ROUTINE, None, || app::change_look(|l| l.mode = 0));
    registry
}

pub fn root() -> impl Widget + 'static {
    // Coming back to the window: the desktop's colors may have changed.
    let active = window_chrome().active;
    watch(move || active.get(), |active, _| {
        app::WINDOW_ACTIVE.store(*active, Ordering::Relaxed);
        if *active { app::refresh_desktop() }
    });

    let mut body = FlexContainer::row();
    body.style = body.style.with_width(FULL).with_flex_grow(1.0).with_flex_basis(CssValue::Dp(0.0)).with_align_items(AlignItems::Stretch);
    body.style.min_height = CssValue::Dp(0.0);
    let mut pages = DynamicView::new(|| (ui().page.get(), ui().app.get()), |(page, _)| vec![page_view(*page)]);
    pages.style = filling();
    // Confetti over any page when a job ends well.
    let pages = Md3Particles::new(ParticleStyle::confetti(), pages).with_burst(ui().done)
        .with_colors(vec![ColorRole::Primary, ColorRole::Tertiary, ColorRole::Secondary]).with_layout_style(filling());
    let mut side = FlexContainer::new(filling()).with_child(pages).with_child(job_bar());
    side.style = side.style.with_width(CssValue::Auto);
    side.style.min_width = CssValue::Dp(0.0);
    body.add_child(DynamicView::new(|| (ui().rail.get(), updates_waiting()), |_| vec![rail()]));
    body.add_child(side);

    let mut shell = FlexContainer::col();
    shell.style = shell.style.with_width(FULL).with_height(FULL);
    shell.add_child(title_bar());
    shell.add_child(body);

    // Keep the hover highlight. The window receives the whole drop once,
    // even when a child widget is under the pointer.
    let drop = FileDropTarget::new(shell);
    let hosted = Md3DialogHost::new(Md3ToastHost::new(app::toasts().clone(), drop), app::dialogs());
    let palette = Md3CommandPalette::new(hosted, commands());
    PALETTE.set(Some(palette.controller().clone()));
    palette
}
