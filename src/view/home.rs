//! The first page: both editors, their state, and what one does most.

use iron_engine_ui::charts::{Md3Plot, Sparkline};
use iron_engine_ui::design::color::{ContrastLevel, DynamicScheme};

use super::*;
use crate::app::span;
use crate::system::Usage;
use crate::theme;

/// Memory, processor and time of an editor, while it is open.
fn usage_of(kind: usize) -> Option<Usage> { ui().running.get()[kind] }

fn usage() -> Option<Usage> { usage_of(ui().app.get()) }

/// The banner's colors, taken from the scheme on show.
fn mesh() -> MeshGradient {
    let look = ui().look.get();
    let (seed, dark) = (theme::seed(&look, ui().app.get(), &ui().wallpaper.get()), theme::is_dark(&look));
    let s = DynamicScheme::from_seed_variant(theme::argb(seed), theme::variant(&look), dark, ContrastLevel::Standard);
    let (a, b, c) = (s.primary_container, s.secondary_container, s.tertiary_container);
    MeshGradient::new(3, vec![a, b, a, b, a, c, a, c, b]).with_point(1, 1, 0.62, 0.42)
}

/// One line about both editors.
fn summary() -> String {
    let ui = ui();
    if ui.checking.get() > 0 { return "Looking for updates…".into() }
    let ready = ui.installs.with(|all| all.iter().filter(|i| i.ready).count());
    let updates = match updates_waiting() { 0 => "no new updates found".to_string(), 1 => "1 update".into(), n => format!("{n} updates") };
    if ready == 0 && updates_waiting() == 0 { "Nothing is installed yet.".into() } else { format!("{ready} installed, {updates}.") }
}

fn banner() -> impl Widget + 'static {
    DynamicView::new(|| ui().job.with(|j| j.is_some()) || ui().starting.get().contains(&true), |busy| {
        let words = share(col(4.0), 220.0)
            .with_child(text("Your apps", TypeRole::HeadlineLarge).with_color_role(ColorRole::OnPrimaryContainer).with_heading_level(1))
            .with_child(text(Prop::derived(summary), TypeRole::BodyLarge).with_color_role(ColorRole::OnPrimaryContainer));
        let mut inner = wrap(20.0);
        inner.style = inner.style.with_width(FULL).with_padding(22.0, 28.0, 22.0, 24.0);
        let inner = inner.with_child(app_icon(76.0)).with_child(words)
            .with_child(button("Check for updates", icons::REFRESH, ButtonVariant::Filled, app::check_updates_now)
                .with_disabled(Prop::derived(|| ui().checking.get() > 0)));
        vec![Box::new(Md3MeshGradient::new(Prop::derived(mesh), inner).with_corner_radius(32.0)
            .with_drift(if *busy { 0.9 } else { 0.0 }).with_layout_style(full()))]
    })
}

fn state_line(kind: usize) -> String {
    if let Some(u) = usage_of(kind) { return format!("Open for {}", span(u.seconds)) }
    if ui().starting.get()[kind] { return "Starting…".into() }
    ui().installs.with(|all| format!("{}{}", all[kind].status, if all[kind].offline { "  /  Offline mode" } else { "" }))
}

/// The main button of an app and what its state allows next to it.
fn app_actions(kind: usize) -> impl Widget + 'static {
    DynamicView::new(move || {
        let (missing, ready, updates) = ui().installs.with(|all| (all[kind].repo_missing, all[kind].ready, all[kind].updates.available));
        (missing, ready, updates, usage_of(kind).is_some(), ui().starting.get()[kind])
    }, move |&(repo_missing, ready, updates, running, starting)| {
        let mut out = row(8.0);
        let act = move |act: fn()| move || app::with_app(kind, act);
        if running {
            out.add_child(button("Force close", icons::STOP_FILL, ButtonVariant::Tonal, act(app::kill_app)).with_destructive(true));
        } else if starting {
            out.add_child(Md3LoadingIndicator::new("Starting"));
        } else if ready {
            if updates { out.add_child(job_button("Update", icons::UPDATE, ButtonVariant::Tonal, act(app::update))) }
            out.add_child(Md3IconMotion::new(button("Open", icons::PLAY_ARROW_FILL, ButtonVariant::Filled, act(app::launch))
                .with_accessible_label(format!("Open {}", EDITORS[kind])), IconEffect::Bounce));
        } else if repo_missing {
            out.add_child(job_button(format!("Get {}", app::APP_NAMES[kind]), icons::DOWNLOAD, ButtonVariant::Filled, act(app::clone_repo)));
        } else {
            out.add_child(button("Set up", icons::ROCKET_LAUNCH_FILL, ButtonVariant::Filled, act(|| app::open_page(Page::Setup))));
        }
        vec![Box::new(out)]
    })
}

/// NuxApps itself, only while it has an update or waits for its restart.
fn own_row() -> impl Widget + 'static {
    DynamicView::new(|| (ui().own_updates.get(), ui().restart.get()), |(updates, restart)| {
        if !updates.available && !restart { return Vec::new() }
        let (title, about) = if *restart { ("NuxApps is updated", "Restart it to use the new version.".to_string()) }
            else { ("NuxApps has an update", crate::backend::change_summary(&updates.commits)) };
        let action = if *restart { job_button("Restart", icons::RESTART_ALT, ButtonVariant::Filled, app::restart) }
            else { job_button("Update NuxApps", icons::UPDATE, ButtonVariant::Filled, app::update_own) };
        let words = share(row(16.0), 260.0).with_child(app_icon(56.0)).with_child(grow(col(2.0))
            .with_child(line(title, TypeRole::TitleMedium).with_heading_level(2))
            .with_child(line(about, TypeRole::BodyMedium)));
        vec![Box::new(card(FillRole::TertiaryContainer).with_layout_style(full().with_padding(14.0, 14.0, 14.0, 18.0))
            .with_child(wrap(12.0).with_child(words).with_child(action))) as Box<dyn Widget>]
    })
}

/// What one seldom does with an installed app.
fn app_menu(kind: usize) -> impl Widget + 'static {
    DynamicView::new(move || ui().installs.with(|all| all[kind].ready), move |ready| {
        if !ready { return Vec::new() }
        let items = vec![
            Md3MenuItem::new("check", "Check the installation"),
            Md3MenuItem::new("entries", "Repair the menu entry"),
            Md3MenuItem::separator(),
            Md3MenuItem::new("log", "Last start's log"),
            Md3MenuItem::new("folder", "Program folder"),
            Md3MenuItem::separator(),
            Md3MenuItem::new("remove", "Uninstall"),
        ];
        vec![Box::new(Md3MenuButton::new("More", items).with_icon(icons::MORE_VERT).with_variant(ButtonVariant::Text)
            .with_accessible_label(format!("More for {}", EDITORS[kind]))
            .with_on_selected(move |id| match id {
                "check" => app::with_app(kind, app::doctor),
                "entries" => app::with_app(kind, app::fix_shortcuts),
                "log" => app::with_app(kind, app::show_launch_log),
                "remove" => app::with_app(kind, app::uninstall),
                "folder" => app::with_app(kind, || app::open_folder(&ui().fields.home.get())),
                _ => {}
            })) as Box<dyn Widget>]
    })
}

fn app_row(kind: usize) -> Md3Card {
    let picture = Md3Image::new(ImageSource::png(PICTURES[kind])).with_size(56.0, 56.0)
        .with_shape(ShapeCorner::Large).with_fit(Fit::Cover).with_alt(EDITORS[kind]);
    // The picture and the words stay together when the buttons move below them.
    let about = share(row(16.0), 260.0).with_child(picture).with_child(grow(col(2.0))
        .with_child(line(EDITORS[kind], TypeRole::TitleMedium).with_heading_level(2))
        .with_child(line(Prop::derived(move || state_line(kind)), TypeRole::BodyMedium).with_color_role(ColorRole::OnSurfaceVariant)));
    card(FillRole::ContainerLow).with_layout_style(full().with_padding(14.0, 14.0, 14.0, 18.0))
        .with_child(wrap(12.0).with_child(about).with_child(row(4.0).with_child(app_actions(kind)).with_child(app_menu(kind))))
}

fn live() -> DynamicView<bool> {
    DynamicView::new(|| usage().is_some(), |on| {
        if !on { return Vec::new() }
        let stage = Stage::new();
        let meter = |path, name: &'static str, value: fn(&Usage) -> String, pick: fn(&(f64, f64)) -> f64, color: usize| {
            let chart = DynamicView::new(|| ui().history.with(|h| h.len()) as u64 ^ usage().map_or(0, |u| u.ticks), move |_| {
                let mut values: Vec<f64> = ui().history.get_untracked().iter().map(pick).collect();
                if values.len() < 2 { values = vec![values.first().copied().unwrap_or(0.0); 2] }
                vec![Box::new(Md3Plot::new(Sparkline::new(name, values).with_area(true).with_color_index(color)).with_height(56.0))]
            });
            card(FillRole::ContainerLow).with_layout_style(cell(260.0).with_padding_all(20.0).with_gap(12.0))
                .with_child(row(10.0).with_child(icon(path, ColorRole::Primary, 22.0)).with_child(grow(col(0.0)).with_child(muted(name, TypeRole::LabelLarge)))
                    .with_child(Md3NumberMotion::new(text(Prop::derived(move || usage().map(|u| value(&u)).unwrap_or_default()), TypeRole::TitleLarge),
                        move || usage().map_or(0, |u| u.memory_mb))))
                .with_child(chart)
        };
        let mut cards = grid()
            .with_child(meter(icons::MEMORY, "Memory", |u| format!("{:.1} GB", f64::from(u.memory_mb) / 1024.0), |h| h.0, 0))
            .with_child(meter(icons::SPEED, "Processor", |u| format!("{} %", u.cpu), |h| h.1, 1));
        cards.style = cards.style.with_padding(16.0, 0.0, 0.0, 0.0);
        let part = stage.enter(full(), cards);
        vec![Box::new(stage.scope.view(part).with_layout_style(full()))]
    })
}

/// What an update brings. Its button is in the row of the app.
fn news(updates: &app::Updates) -> FlexContainer {
    let count = updates.count.max(1);
    let mut list = col(4.0);
    for commit in updates.commits.lines().take(4) {
        let subject = commit.split_once(' ').map_or(commit, |c| c.1);
        list.add_child(line(format!("•  {subject}"), TypeRole::BodyMedium));
    }
    col(12.0).with_child(heading(icons::DOWNLOAD, &format!("{count} new change{}", if count == 1 { "" } else { "s" }), crate::backend::change_summary(&updates.commits)))
        .with_child(list)
}

fn internet() -> FlexContainer {
    let app = ui().app.get_untracked();
    let switch = |name: &str, about: &str, tools: bool| row(12.0)
        .with_child(grow(col(2.0)).with_child(text(name.to_string(), TypeRole::BodyLarge)).with_child(muted(about.to_string(), TypeRole::BodySmall)))
        .with_child(Md3Switch::new(Prop::derived(move || !ui().offline.get()[usize::from(tools)]))
            .with_accessible_description(name).with_on_change(move |_| app::toggle_network(tools)));
    col(12.0).with_child(heading(icons::WIFI, "Internet access", "Changes count from the next start."))
        .with_child(switch(EDITORS[app], "Sign-in, fonts and cloud features need it.", false))
        .with_child(switch("Plug-in tools", "Licence managers and downloaders.", true))
}

/// The selected editor, once one is installed.
fn details() -> impl Widget + 'static {
    DynamicView::new(|| (ui().installs.with(|all| all.iter().any(|i| i.ready)), ui().install().ready, ui().install().updates), |(any, ready, updates)| {
        if !any { return Vec::new() }
        let stage = Stage::new();
        let mut title = wrap(12.0).with_child(share(col(0.0), 160.0).with_child(text("Details", TypeRole::TitleLarge).with_heading_level(2)))
            .with_child_box(editor_switch());
        title.style = title.style.with_width(FULL).with_padding(8.0, 0.0, 0.0, 4.0);
        let mut out = col(16.0).with_child(FlexContainer::new(full()).with_child(stage.enter(full(), title)).with_child(live()));
        out.style = out.style.with_width(FULL);
        let part = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
        let mut cards = grid();
        if !ready {
            let about = format!("{} is not installed yet.", EDITORS[ui().app.get_untracked()]);
            cards.add_child(stage.enter(full(), muted(about, TypeRole::BodyMedium)));
        } else {
            if updates.available { cards.add_child(stage.enter(cell(320.0), part(news(updates)))) }
            cards.add_child(stage.enter(cell(320.0), part(internet())));
        }
        vec![Box::new(stage.scope.view(out.with_child(cards)).with_layout_style(full())) as Box<dyn Widget>]
    })
}

pub fn build() -> Box<dyn Widget> {
    let stage = Stage::new();
    let mut content = col(16.0);
    content.style = content.style.with_padding(12.0, 28.0, 28.0, 12.0).with_width(FULL);
    content.style.max_width = CssValue::Dp(1180.0);

    content.add_child(stage.enter(full(), banner()));
    let mut apps = col(8.0);
    apps.style = apps.style.with_width(FULL);
    apps.add_child(own_row());
    // The order of the editors never changes, whichever is selected.
    for kind in 0..EDITORS.len() { apps.add_child(stage.enter(full(), app_row(kind))) }
    content.add_child(apps);

    content.add_child(details());

    let mut center = FlexContainer::col();
    center.style = center.style.with_width(FULL).with_align_items(AlignItems::Center);
    stage.page(FlexContainer::new(filling()).with_child(Md3ScrollView::new(center.with_child(content))))
}
