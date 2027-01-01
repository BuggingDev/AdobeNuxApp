//! Plug-ins: install, what is there and its removal, other programs.

use std::rc::Rc;

use super::*;
use crate::app::Pick;
use crate::backend::{PluginApp, PluginEntry, PluginInventory};

fn matches(words: &[&str]) -> bool {
    let search = ui().plugin_filter.get().trim().to_lowercase();
    search.is_empty() || words.iter().any(|w| w.to_lowercase().contains(&search))
}

fn install() -> FlexContainer {
    col(12.0).with_child(heading(icons::UPLOAD_FILE, "Install a plug-in", "Drop trusted packages here. Without Xvfb, setup opens on your desktop."))
        .with_child(row(8.0)
            .with_child(grow(FlexContainer::col()).with_child(field("Package or folder", ui().plugin_path).with_leading_icon(icons::PACKAGE_2)
                .with_on_submit(|_| app::install_plugin())))
            .with_child(Md3IconButton::new(icons::DESCRIPTION, "Choose a file").with_tooltip("Choose a file").with_on_click(|| app::pick(Pick::Plugin)))
            .with_child(Md3IconButton::new(icons::FOLDER_OPEN, "Choose a folder").with_tooltip("Choose a folder").with_on_click(|| app::pick(Pick::PluginFolder))))
        .with_child(wrap(8.0).with_child(field_button("Install", icons::DOWNLOAD, ButtonVariant::Filled, ui().plugin_path, app::install_plugin)))
}

fn app_card(app: &PluginApp) -> Md3HoverTilt {
    let (open, remove, folder) = (app.clone(), app.clone(), app.folder.clone());
    let mut actions = wrap(4.0).with_child(button("Open", icons::PLAY_ARROW, ButtonVariant::Tonal, move || app::launch_plugin(&open)));
    if !folder.is_empty() {
        actions.add_child(Md3IconButton::new(icons::FOLDER_OPEN, "Open its folder").with_tooltip("Open its folder").with_on_click(move || app::open_folder(&folder)));
    }
    if !app.uninstall.is_empty() {
        actions.add_child(Md3IconButton::new(icons::DELETE, "Uninstall").with_tooltip("Uninstall").with_on_click(move || app::uninstall_plugin_app(&remove)));
    }
    let mark = FlexDivStyle::center().with_width(CssValue::Dp(44.0)).with_height(CssValue::Dp(44.0)).with_flex_shrink(0.0);
    let mark = Md3Card::new(CardVariant::Filled).with_hover_lift(false).with_layout_style(mark)
        .with_style(StyleOverride::NONE.fill(FillRole::TertiaryContainer).corner(CornerRole::Large))
        .with_child(text(app.badge.clone(), TypeRole::TitleMedium).with_color_role(ColorRole::OnTertiaryContainer));
    let body = card(FillRole::ContainerHigh).with_layout_style(full().with_padding_all(16.0).with_gap(12.0))
        .with_child(row(12.0).with_child(mark).with_child(grow(col(2.0))
            .with_child(line(app.name.clone(), TypeRole::TitleSmall))
            .with_child(line(app.detail.clone(), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant))))
        .with_child(actions);
    Md3HoverTilt::new(body).with_max_angle(0.05).with_layout_style(full())
}

fn group(title: &str, path: &'static str, entries: &[PluginEntry]) -> Option<Md3Card> {
    let shown: Vec<&PluginEntry> = entries.iter().filter(|e| matches(&[&e.name, &e.detail])).collect();
    if shown.is_empty() { return None }
    let mut rows = col(0.0);
    for entry in &shown {
        let mut words = grow(col(0.0)).with_child(line(entry.name.clone(), TypeRole::BodyMedium));
        if !entry.detail.is_empty() { words.add_child(line(entry.detail.clone(), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant)) }
        let mut item = row(8.0).with_child(words);
        item.style.min_height = CssValue::Dp(48.0);
        if !entry.item.is_empty() {
            let (name, file) = (entry.name.clone(), entry.item.clone());
            item.add_child(Md3IconButton::new(icons::DELETE, format!("Remove {name}")).with_tooltip("Remove").with_on_click(move || app::remove_plugin(&name, &file)));
        }
        rows.add_child(item);
    }
    Some(card(FillRole::ContainerLow).with_layout_style(inside())
        .with_child(row(12.0).with_child(icon(path, ColorRole::Primary, 22.0))
            .with_child(grow(col(0.0)).with_child(text(title.to_string(), TypeRole::TitleSmall)))
            .with_child(muted(shown.len().to_string(), TypeRole::LabelLarge)))
        .with_child(rows))
}

fn found(inventory: &Rc<PluginInventory>) -> Vec<Box<dyn Widget>> {
    let stage = Stage::new();
    let mut out = col(16.0);
    out.style = out.style.with_width(FULL);
    let apps: Vec<&PluginApp> = inventory.apps.iter().filter(|a| matches(&[&a.name, &a.detail])).collect();
    if !apps.is_empty() {
        out.add_child(stage.enter(full(), text("Plug-in apps", TypeRole::TitleMedium).with_heading_level(2)));
        let mut cards = grid();
        for app in apps { cards.add_child(stage.enter(cell(270.0), app_card(app))) }
        out.add_child(cards);
    }
    let mut lists = grid();
    let mut any = false;
    for (title, path, entries) in [
        ("Effects and importers", icons::AUTO_AWESOME, &inventory.shared),
        ("Panels (CEP)", icons::WIDGETS, &inventory.extensions),
        ("Panels (UXP)", icons::TAB, &inventory.uxp),
        ("Audio (VST3)", icons::GRAPHIC_EQ, &inventory.vst3),
    ] {
        if let Some(list) = group(title, path, entries) { any = true; lists.add_child(stage.enter(cell(300.0), list)) }
    }
    if any { out.add_child(lists) }
    if out.children.is_empty() {
        let searching = !ui().plugin_filter.get().trim().is_empty();
        out.add_child(stage.enter(full(), if searching { note(icons::SEARCH, "Nothing matches", "Try another name.") }
            else { note(icons::EXTENSION, "No plug-ins yet", "Drop a package in this window to install the first one.") }));
    }
    if !inventory.folders.is_empty() {
        let mut folders = wrap(8.0);
        for folder in &inventory.folders {
            let path = folder.path.clone();
            folders.add_child(Md3Chip::new(folder.label.clone()).with_leading_icon(icons::FOLDER).with_on_click(move || app::open_folder(&path)));
        }
        out.add_child(stage.enter(full(), col(10.0).with_child(text("Folders", TypeRole::TitleMedium)).with_child(folders)));
    }
    vec![Box::new(stage.scope.view(out).with_layout_style(full()))]
}

fn program() -> FlexContainer {
    col(12.0).with_child(heading(icons::INSTALL_DESKTOP, "Run a Windows program", "In the same Windows folder as the editor."))
        .with_child(field("Program, for example C:\\Tools\\setup.exe", ui().program).with_on_submit(|_| app::run_program()))
        .with_child(field("Arguments", ui().program_args).with_on_submit(|_| app::run_program()))
        .with_child(wrap(8.0).with_child(field_button("Run", icons::PLAY_ARROW, ButtonVariant::Tonal, ui().program, app::run_program)))
}

pub fn build() -> Box<dyn Widget> {
    let refresh: Box<dyn Widget> = Box::new(Md3IconButton::new(icons::REFRESH, "Look again").with_tooltip("Look again").with_on_click(|| app::scan_plugins(true)));
    let mut search = FlexContainer::new(FlexDivStyle::col().with_width(CssValue::Dp(260.0)));
    search.add_child(Md3TextField::new("Search").with_value(ui().plugin_filter).with_leading_icon(icons::SEARCH));
    Stage::new().scrolling("Plug-ins", Prop::derived(|| ui().prefix.get()), vec![Box::new(search), refresh, editor_switch()], |stage, content| {
        content.add_child(DynamicView::new(|| ui().plugin_status.get(), |status| {
            if status.is_empty() { return Vec::new() }
            vec![Box::new(Md3InlineAlert::new(Severity::Info, status.clone())) as Box<dyn Widget>]
        }));
        let low = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
        content.add_child(stage.enter(full(), card(FillRole::PrimaryContainer).with_layout_style(full().with_padding_all(20.0)).with_child(install())));
        content.add_child(DynamicView::new(|| (ui().inventory.get().map(|i| Rc::as_ptr(&i) as usize), ui().plugin_filter.get()), |_| {
            match ui().inventory.get_untracked() {
                Some(inventory) => found(&inventory),
                None => vec![Box::new(waiting("Looking through the plug-in folders")) as Box<dyn Widget>],
            }
        }));
        content.add_child(stage.enter(full(), low(program())));
    })
}
