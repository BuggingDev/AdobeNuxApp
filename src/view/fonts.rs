//! Linux fonts for both editors, independent of the selected Wine prefix.

use super::*;
use crate::app::Pick;
use crate::backend::FONT_SOURCES;

fn local() -> FlexContainer {
    let wayland = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()));
    let title = if wayland { "Install local fonts" } else { "Drop fonts here" };
    let mut area = col(8.0);
    area.style = area.style.with_align_items(AlignItems::Center).with_width(FULL);
    area.with_child(icon(icons::UPLOAD_FILE, ColorRole::OnPrimaryContainer, 40.0))
        .with_child(FlexContainer::new(full().with_gap(4.0))
            .with_child(text(title, TypeRole::TitleLarge).with_align(TextAlign::Center).with_color_role(ColorRole::OnPrimaryContainer))
            .with_child(text("TTF, OTF, TTC or a ZIP of fonts", TypeRole::BodyMedium).with_align(TextAlign::Center).with_color_role(ColorRole::OnPrimaryContainer)))
        .with_child(job_button("Choose files", icons::FOLDER_OPEN, ButtonVariant::Filled, || app::pick(Pick::Fonts)))
}

fn download() -> FlexContainer {
    let family = ui().font_family;
    let mut sources = wrap(6.0);
    for name in FONT_SOURCES {
        sources.add_child(Md3Chip::new(name).with_kind(ChipKind::Filter)
            .with_selected(Prop::derived(move || ui().font_source.get() == name))
            .with_on_click(move || ui().font_source.set(name)));
    }
    col(12.0)
        .with_child(heading(icons::FONT_DOWNLOAD, "Install by name or path", "Choose a download source or paste a local font path for offline installation."))
        .with_child(sources)
        .with_child(wrap(12.0)
            .with_child(share(col(0.0), 240.0).with_child(field("Font name or file path", family)
                .with_on_submit(|_| app::download_font())))
            .with_child(field_button("Install", icons::DOWNLOAD, ButtonVariant::Tonal, family, app::download_font)))
        .with_child(muted("Check the font license before commercial use.", TypeRole::BodySmall))
}

pub fn build() -> Box<dyn Widget> {
    let status = ui().font_status;
    let about = Prop::derived(move || {
        let result = status.get();
        if result.is_empty() { "New fonts show up in Premiere Pro and After Effects right away, even while they are open.".to_owned() }
        else { result }
    });
    Stage::new().scrolling("Fonts", about,
        vec![Box::new(job_button("Refresh editors", icons::REFRESH, ButtonVariant::Tonal, app::refresh_fonts))], |stage, content| {
        content.add_child(stage.enter(full(), card(FillRole::PrimaryContainer).with_layout_style(inside()).with_child(local())));
        content.add_child(stage.enter(full(), card(FillRole::ContainerLow).with_layout_style(inside()).with_child(download())));
    })
}
