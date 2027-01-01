//! Settings: the look, the shortcuts, this machine.

use super::*;
use crate::backend::{ColorSource, Look};
use crate::theme::{self, PALETTE, VARIANT_NAMES, argb};

fn segments(name: &str, items: &[(&str, &'static str)], selected: impl Fn() -> usize + 'static, act: impl Fn(usize) + 'static) -> Box<dyn Widget> {
    let list = items.iter().map(|(label, path)| {
        let s = SegmentedButtonSegment::new(*label);
        if path.is_empty() { s } else { s.with_icon(path) }
    }).collect();
    match Md3SegmentedButton::new(name, list, SegmentedButtonMode::Single) {
        Ok(b) => Box::new(b.with_selected_indices(Prop::derived(move || vec![selected()])).with_on_change(move |s| if let Some(i) = s.first() { act(*i) })),
        Err(_) => Box::new(FlexContainer::row()),
    }
}

/// The box of a small tile.
fn tile(width: CssValue) -> FlexDivStyle {
    // The check mark of a chosen tile sits in the right corner.
    let (left, right) = if width == CssValue::Auto { (14.0, 28.0) } else { (0.0, 0.0) };
    FlexDivStyle::center().with_width(width).with_height(CssValue::Dp(48.0)).with_flex_shrink(0.0).with_padding(0.0, right, 0.0, left)
}

fn dot(color: u32, size: f32) -> FlexContainer {
    let style = FlexDivStyle::center().with_width(CssValue::Dp(size)).with_height(CssValue::Dp(size)).with_flex_shrink(0.0);
    FlexContainer::new(style).with_box_style(BoxStyle::new().background(argb(color)).corner_radius(size / 2.0))
}

fn source(kind: ColorSource, name: &'static str, path: &'static str, color: impl Fn() -> Option<u32> + 'static) -> Md3SelectableTile {
    let c = row(12.0);
    Md3SelectableTile::new(name).with_layout_style(tile(CssValue::Auto)).with_selected_when(move || ui().look.get().source == kind)
        .with_on_activate(move || app::change_look(|l| l.source = kind))
        .with_child(c.with_child(icon(path, ColorRole::OnSurfaceVariant, 22.0)).with_child(text(name, TypeRole::LabelLarge))
            .with_child(DynamicView::new(color, |c| c.map(|c| Box::new(dot(c, 20.0)) as Box<dyn Widget>).into_iter().collect())))
}

fn colors() -> FlexContainer {
    let sources = wrap(8.0)
        .with_child(source(ColorSource::Wallpaper, "Wallpaper", icons::WALLPAPER, || ui().wallpaper.get().first().copied()))
        .with_child(source(ColorSource::Accent, "Desktop accent", icons::FORMAT_PAINT, || { ui().wallpaper.get(); theme::accent() }))
        .with_child(source(ColorSource::Editor, "Editor", icons::AUTO_AWESOME, || Some(theme::seed(&Look { source: ColorSource::Editor, ..ui().look.get() }, ui().app.get(), &[]))))
        .with_child(source(ColorSource::Picked, "My color", icons::COLORIZE, || Some(ui().look.get().picked)));
    let swatches = DynamicView::new(|| (ui().wallpaper.get(), ui().look.get().picked), |(wallpaper, picked)| {
        let mut out = wrap(8.0);
        let named = PALETTE.iter().map(|(name, c)| (name.to_string(), *c));
        for (name, color) in wallpaper.iter().skip(1).map(|c| ("From the wallpaper".to_string(), *c)).chain(named) {
            let on = ui().look.get_untracked().source == ColorSource::Picked && *picked == color;
            out.add_child(Md3SelectableTile::new(name).with_layout_style(tile(CssValue::Dp(48.0))).with_child(dot(color, if on { 36.0 } else { 28.0 })).with_selected_when(move || {
                let look = ui().look.get(); look.source == ColorSource::Picked && look.picked == color
            }).with_on_activate(move || app::change_look(|l| { l.source = ColorSource::Picked; l.picked = color })));
        }
        out.add_child(Md3ColorField::new("Any color", argb(*picked)).with_on_change(|c| {
            app::change_look(|l| { l.source = ColorSource::Picked; l.picked = c.0 & 0xffffff });
        }));
        vec![Box::new(out)]
    });
    let mut styles = wrap(8.0);
    for (i, name) in VARIANT_NAMES.iter().enumerate() {
        styles.add_child(Md3Chip::new(*name).with_kind(ChipKind::Filter).with_selected(Prop::derived(move || ui().look.get().variant == i))
            .with_on_click(move || app::change_look(|l| l.variant = i)));
    }
    col(14.0).with_child(heading(icons::PALETTE, "Color", "One color makes the whole theme."))
        .with_child(sources).with_child(swatches)
        .with_child(muted("Style", TypeRole::LabelLarge)).with_child(styles)
}

fn switch(name: &'static str, about: &'static str, on: fn(&Look) -> bool, set: fn(&mut Look, bool)) -> FlexContainer {
    row(12.0).with_child(grow(col(2.0)).with_child(text(name, TypeRole::BodyLarge)).with_child(muted(about, TypeRole::BodySmall)))
        .with_child(Md3Switch::new(Prop::derived(move || on(&ui().look.get()))).with_accessible_description(name)
            .with_on_change(move |v| app::change_look(|l| set(l, v))))
}

fn look() -> FlexContainer {
    const SIZES: [u32; 5] = [90, 100, 110, 125, 150];
    col(14.0).with_child(heading(icons::CONTRAST, "Look", "Light, dark, contrast, motion and text."))
        .with_child_box(segments("Light or dark", &[("Desktop", icons::ROUTINE), ("Light", icons::LIGHT_MODE), ("Dark", icons::DARK_MODE)],
            || ui().look.get().mode, |i| app::change_look(|l| l.mode = i)))
        .with_child(muted("Text size", TypeRole::LabelLarge))
        .with_child_box(segments("Text size", &[("90", ""), ("100", ""), ("110", ""), ("125", ""), ("150", "")],
            || SIZES.iter().position(|s| *s == ui().look.get().text_percent).unwrap_or(1), |i| app::change_look(|l| l.text_percent = SIZES[i])))
        .with_child(switch("High contrast", "Stronger text and outlines.", |l| l.high_contrast, |l, v| l.high_contrast = v))
        .with_child(switch("Less motion", "Short fades instead of movement.", |l| l.reduce_motion, |l, v| l.reduce_motion = v))
}

fn shortcuts() -> FlexContainer {
    let mut out = col(10.0).with_child(heading(icons::KEYBOARD_COMMAND_KEY, "Shortcuts", "Every command is in the palette."));
    for (keys, what) in [("Ctrl+K", "All commands"), ("Ctrl+Enter", "Launch the editor"), ("Ctrl+E", "Switch the editor"),
        ("Ctrl+U", "Update"), ("Ctrl+D", "Check the installation"), ("Alt+1", "Pages, up to Alt+7"), ("Alt+8", "Fonts")] {
        let mut item = row(12.0).with_child(grow(FlexContainer::col()).with_child(text(what, TypeRole::BodyMedium)));
        if let Ok(keys) = Md3Kbd::parse(keys) { item.add_child(keys) }
        out.add_child(item);
    }
    out
}

fn machine() -> FlexContainer {
    let rows = DynamicView::new(|| ui().machine.get(), |rows| {
        let mut out = col(10.0);
        for (name, value) in rows {
            out.add_child(col(0.0).with_child(muted(*name, TypeRole::LabelMedium)).with_child(text(value.clone(), TypeRole::BodyMedium)));
        }
        vec![Box::new(out)]
    });
    col(14.0).with_child(heading(icons::MONITOR, "This computer", concat!("NuxApps ", env!("CARGO_PKG_VERSION"))))
        .with_child(rows)
        .with_child(job_button("Report a bug", icons::BUG_REPORT, ButtonVariant::Tonal, app::report_bug))
}

pub fn build() -> Box<dyn Widget> {
    Stage::new().scrolling("Settings", "Applied at once and kept.", Vec::new(), |stage, content| {
        let part = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
        let mut cards = grid();
        cards.add_child(stage.enter(cell(660.0), part(colors())));
        for child in [look(), shortcuts(), machine()] { cards.add_child(stage.enter(cell(320.0), part(child))) }
        content.add_child(cards);
    })
}
