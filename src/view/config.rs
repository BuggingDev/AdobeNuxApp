//! Options: the editor's configuration file as a form.

use super::*;
use crate::backend::{ConfigField, FIELD_CHOICE};

fn control(item: &ConfigField, now: Signal<String>) -> Box<dyn Widget> {
    let def = item.def;
    if def.kind != FIELD_CHOICE {
        return Box::new(wide(Md3TextField::new("")).with_placeholder(def.placeholder).with_value(now).with_on_change(move |v| app::edit_config(def.key, v)));
    }
    let mut options: Vec<(String, String)> = def.options.iter().skip(1).map(|(label, value)| (label.to_string(), value.to_string())).collect();
    // A value written by hand stays a choice.
    if !item.is_default(&item.value) && !options.iter().any(|o| o.1 == item.value) { options.push((item.value.clone(), item.value.clone())) }
    let mut chips = wrap(8.0);
    for (label, value) in options {
        let mine = value.clone();
        chips.add_child(Md3Chip::new(label).with_kind(ChipKind::Filter).with_selected(Prop::derived(move || now.get() == mine))
            .with_on_click(move || { now.set(value.clone()); app::edit_config(def.key, &value) }));
    }
    Box::new(chips)
}

/// Takes a changed setting back to its default. Its place is kept, so nothing moves when it shows.
fn reset(item: &ConfigField, now: Signal<String>) -> FlexContainer {
    let place = FlexDivStyle::center().with_width(CssValue::Dp(48.0)).with_height(CssValue::Dp(48.0)).with_flex_shrink(0.0);
    let (field, label) = (item.clone(), format!("Reset {} to its default", item.def.label));
    FlexContainer::new(place).with_child(DynamicView::new(move || field.can_reset() && !field.is_default(&now.get()), {
        let field = item.clone();
        move |changed| {
            if !changed { return Vec::new() }
            let field = field.clone();
            vec![Box::new(Md3IconButton::new(icons::RESTART_ALT, label.clone()).with_tooltip("Reset to default")
                .with_on_click(move || { now.set(field.default.clone()); app::edit_config(field.def.key, "") })) as Box<dyn Widget>]
        }
    }))
}

fn option(item: &ConfigField) -> Md3Card {
    let now = Signal::new(item.value.clone());
    let side = share(row(8.0), 300.0).with_child(grow(FlexContainer::col()).with_child_box(control(item, now))).with_child(reset(item, now));
    let key = if item.def.kind == FIELD_CHOICE { format!("{}  /  Default: {}", item.def.key, item.def.options[0].0) } else { item.def.key.to_string() };
    let line = wrap(16.0)
        .with_child(share(col(2.0), 300.0).with_child(text(item.def.label, TypeRole::BodyLarge)).with_child(muted(item.def.description, TypeRole::BodySmall))
            .with_child(text(key, TypeRole::LabelSmall).with_color_role(ColorRole::Outline)))
        .with_child(side);
    card(FillRole::ContainerLow).with_layout_style(full().with_padding(18.0, 8.0, 18.0, 18.0)).with_child(line)
}

fn save_bar() -> DynamicView<bool> {
    DynamicView::new(|| ui().edits.get() > 0, |on| {
        if !on { return Vec::new() }
        let stage = Stage::new();
        let bar = card(FillRole::TertiaryContainer).with_layout_style(full().with_padding(12.0, 16.0, 12.0, 20.0)).with_child(row(12.0)
            .with_child(grow(col(0.0)).with_child(text(Prop::derived(|| match ui().edits.get() {
                1 => "1 change is not saved".to_string(), n => format!("{n} changes are not saved"),
            }), TypeRole::TitleSmall).with_color_role(ColorRole::OnTertiaryContainer)))
            .with_child(button("Discard", icons::RESTART_ALT, ButtonVariant::Text, app::reload_config))
            .with_child(job_button("Save", icons::SAVE, ButtonVariant::Filled, app::save_config)));
        let part = stage.enter(full(), bar);
        vec![Box::new(stage.scope.view(FlexContainer::new(full().with_padding(8.0, 28.0, 14.0, 12.0)).with_child(part)).with_layout_style(full()))]
    })
}

pub fn build() -> Box<dyn Widget> {
    let app = ui().app.get_untracked();
    let path = app::profile().config_path;
    let reload: Box<dyn Widget> = Box::new(Md3IconButton::new(icons::REFRESH, "Read the file again").with_tooltip("Read the file again").with_on_click(app::reload_config));
    let page = Stage::new().scrolling("Options", format!("{} reads these on its next start. File: {path}", EDITORS[app]), vec![reload, editor_switch()], |_, content| {
        content.add_child(DynamicView::new(|| ui().config_read.get(), |_| {
            let stage = Stage::new();
            let mut out = col(8.0);
            out.style = out.style.with_width(FULL);
            let fields = ui().config.get_untracked();
            let (rest, common): (Vec<_>, Vec<_>) = fields.iter().partition(|f| f.def.kind != FIELD_CHOICE);
            for item in common { out.add_child(stage.enter(full(), option(item))) }
            if !rest.is_empty() { out.add_child(stage.enter(full().with_padding(12.0, 0.0, 0.0, 4.0), text("Folders and values", TypeRole::TitleMedium))) }
            for item in rest { out.add_child(stage.enter(full(), option(item))) }
            vec![Box::new(stage.scope.view(out).with_layout_style(full()))]
        }));
    });
    Box::new(FlexContainer::new(filling()).with_child(FlexContainer::new(filling()).with_child_box(page)).with_child(save_bar()))
}
