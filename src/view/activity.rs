//! Activity: everything NuxApps and its installers said, and a terminal line.

use iron_engine_ui::widgets::ListItemProvider;

use super::*;
use crate::app::{LogFilter, LogLine};
use crate::backend::LineKind;

fn colors(kind: LineKind) -> (ColorRole, TypeRole) {
    match kind {
        LineKind::Error => (ColorRole::Error, TypeRole::BodyMedium),
        LineKind::Warn => (ColorRole::Tertiary, TypeRole::BodyMedium),
        LineKind::Ready | LineKind::Command => (ColorRole::Primary, TypeRole::BodyMedium),
        LineKind::Title => (ColorRole::OnSurface, TypeRole::TitleSmall),
        LineKind::Info => (ColorRole::OnSurfaceVariant, TypeRole::BodyMedium),
    }
}

fn log_row(item: &LogLine) -> Box<dyn Widget> {
    let (color, role) = colors(item.kind);
    let mut out = row(12.0);
    out.style = out.style.with_padding(1.0, 12.0, 1.0, 12.0).with_align_items(AlignItems::FlexStart).with_width(FULL);
    let time = FlexContainer::new(FlexDivStyle::col().with_width(CssValue::Dp(44.0)).with_flex_shrink(0.0).with_padding(2.0, 0.0, 0.0, 0.0));
    Box::new(out
        .with_child(time.with_child(muted(item.time.clone(), TypeRole::LabelSmall)))
        .with_child(grow(FlexContainer::col()).with_child(
            text(item.text.clone(), role).with_color_role(color).with_selectable(true).with_search_highlight(ui().log_search))))
}

pub fn build() -> Box<dyn Widget> {
    let stage = Stage::new();
    let list = app::shown_log();
    let scroll = ScrollState::new();
    scroll.request_scroll_to(0.0, f32::MAX);
    // New lines keep the end in view, unless the reader scrolled up.
    let changed = list.revision_signal();
    let end = scroll.clone();
    watch(move || changed.get(), move |_, _| {
        if end.offset() >= end.max_offset().1 - 60.0 { end.request_scroll_to(0.0, f32::MAX) }
    });
    let filters = [(LogFilter::All, "All"), (LogFilter::Problems, "Problems"), (LogFilter::Steps, "Steps")];
    let mut tools = wrap(8.0);
    for (filter, name) in filters {
        tools.add_child(Md3Chip::new(name).with_kind(ChipKind::Filter).with_selected(Prop::derived(move || ui().log_filter.get() == filter))
            .with_on_click(move || { ui().log_filter.set(filter); app::filter_log() }));
    }
    tools.add_child(spacer());
    let search = FlexContainer::new(FlexDivStyle::col().with_width(CssValue::Dp(240.0)));
    // One group, so a narrow window moves it to the next line whole.
    let mut group = row(8.0).with_child(search.with_child(Md3TextField::new("Search").with_value(ui().log_search).with_leading_icon(icons::SEARCH)
        .with_on_change(|_| app::filter_log())));
    let action = |path, name: &str, act: fn()| Md3IconButton::new(path, name).with_tooltip(name).with_on_click(act);
    group.add_child(action(icons::CONTENT_COPY, "Copy these lines", app::copy_log));
    group.add_child(action(icons::DELETE_SWEEP, "Clear", app::clear_log));
    tools.add_child(group);

    let provider = ListItemProvider::new((*list).clone(), log_row, |l: &LogLine| format!("{} {}", l.time, l.text));
    let lines = VirtualList::new(provider, ItemExtent::Variable).with_state(scroll);
    let mut frame = filling();
    frame = frame.with_padding(12.0, 0.0, 12.0, 0.0);
    let frame = card(FillRole::ContainerLowest).with_layout_style(frame).with_child(FlexContainer::new(filling()).with_child(lines));

    let prompt = row(8.0)
        .with_child(grow(FlexContainer::col()).with_child(wide(Md3TextField::new("Command, run in the repository folder")).with_value(ui().shell)
            .with_leading_icon(icons::TERMINAL).with_on_submit(|_| app::run_command())))
        .with_child(Md3IconButton::new(icons::SEND_FILL, "Run").with_variant(IconButtonVariant::Filled).with_tooltip_shortcut("Run", "Enter").with_on_click(app::run_command));

    let mut content = FlexContainer::new(filling().with_padding(12.0, 28.0, 20.0, 12.0).with_gap(12.0));
    content.add_child(stage.enter(full(), title_row("Activity", "What NuxApps and its installers do.", Vec::new())));
    content.add_child(stage.enter(full(), tools));
    content.add_child(stage.enter(filling(), frame));
    content.add_child(stage.enter(full(), prompt));
    stage.page(content)
}
