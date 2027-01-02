//! Linux fonts for both editors, independent of the selected Wine prefix.

use std::rc::Rc;

use iron_engine_ui::widgets::image::{Fit, ImageAlignment};

use super::*;
use crate::app::{FontSearch, Pick};
use crate::backend::{FONT_SOURCES, FontHit, FontPicture, OwnFont};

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

fn find() -> FlexContainer {
    let family = ui().font_family;
    let mut sources = wrap(6.0);
    for name in FONT_SOURCES {
        sources.add_child(Md3Chip::new(if name == "Auto" { "All sites" } else { name }).with_kind(ChipKind::Filter)
            .with_selected(Prop::derived(move || ui().font_source.get() == name))
            .with_on_click(move || app::choose_font_source(name)));
    }
    let before = RefCell::new(family.get_untracked());
    col(12.0)
        .with_child(heading(icons::SEARCH, "Find a font", "Type a name to search, or paste a link. A pasted font link installs by itself."))
        .with_child(wrap(12.0)
            .with_child(share(col(0.0), 240.0).with_child(field("Font name or link", family)
                .with_on_change(move |now| { let old = before.replace(now.to_owned()); app::font_text_changed(&old, now) })
                .with_on_submit(|_| app::find_font())))
            .with_child(field_button("Search", icons::SEARCH, ButtonVariant::Filled, family, app::find_font)))
        .with_child(sources)
}

/// The font's name in its own letters, in the color of the text around it.
fn picture(picture: &FontPicture, dark: bool) -> Md3Image {
    let (width, height) = (picture.width as f32, picture.height as f32);
    let scale = (34.0 / height).min(300.0 / width);
    let ink = if dark { [230, 225, 229] } else { [29, 27, 32] };
    Md3Image::new(ImageSource::rgba(picture.width, picture.height, picture.rgba(ink)))
        .with_fit(Fit::Contain).with_alignment(ImageAlignment::new(0.0, 0.5)).with_size(width * scale, height * scale).decorative()
}

fn hit(font: &FontHit, dark: bool) -> FlexContainer {
    let (name, link, page) = (font.name.clone(), font.link.clone(), font.link.clone());
    let mut words = grow(col(4.0));
    match &font.picture {
        Some(shown) => {
            words.add_child(picture(shown, dark));
            words.add_child(line(font.name.clone(), TypeRole::TitleSmall));
        }
        None => words.add_child(line(font.name.clone(), TypeRole::HeadlineSmall)),
    }
    words.add_child(line(font.about.clone(), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant));
    let mut item = row(8.0).with_child(words)
        .with_child(Md3IconButton::new(icons::OPEN_IN_NEW, format!("Open the page of {name}")).with_tooltip("Open its page").with_on_click(move || app::open_link(&page)))
        .with_child(job_button("Install", icons::DOWNLOAD, ButtonVariant::Tonal, move || app::install_font_link(&link, &name)));
    item.style = item.style.with_padding(10.0, 0.0, 10.0, 0.0);
    item
}

fn results(query: &str, hits: &Rc<Vec<FontHit>>, silent: &str, dark: bool) -> FlexContainer {
    let mut out = col(4.0);
    if hits.is_empty() {
        out.add_child(if silent.is_empty() { note(icons::SEARCH, &format!("No font named {query}"), "Check the spelling, or paste the link of the font's page.") }
            else { note(icons::SEARCH, "Nothing found", "Some sites did not answer. Check your connection and search again.") });
    } else {
        out.add_child(text(format!("Results for {query}"), TypeRole::TitleMedium).with_heading_level(2));
        for font in hits.iter() { out.add_child(hit(font, dark)) }
        out.add_child(muted("Check the font license before commercial use.", TypeRole::BodySmall));
    }
    if !silent.is_empty() { out.add_child(muted(format!("No answer from {silent}."), TypeRole::BodySmall)) }
    out
}

fn own(fonts: &[OwnFont]) -> FlexContainer {
    let mut out = col(4.0).with_child(text("Installed with NuxApps", TypeRole::TitleMedium).with_heading_level(2));
    for font in fonts {
        let (name, shown) = (font.name.clone(), font.clone());
        let mut item = row(8.0)
            .with_child(grow(col(2.0)).with_child(line(name.clone(), TypeRole::BodyLarge))
                .with_child(line(font.about.clone(), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant)))
            .with_child(Md3IconButton::new(icons::DELETE, format!("Remove {name}")).with_tooltip("Remove").with_on_click(move || app::remove_font(&shown)));
        item.style = item.style.with_padding(4.0, 0.0, 4.0, 0.0);
        out.add_child(item);
    }
    out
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
        let low = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
        content.add_child(stage.enter(full(), low(find())));
        content.add_child(stage.enter(full(), DynamicView::new(|| {
            let key = match ui().font_search.get() {
                FontSearch::None => (0, 0, String::new()),
                FontSearch::Running(query) => (1, 0, query),
                FontSearch::Done(query, hits, _) => (2, Rc::as_ptr(&hits) as usize, query),
            };
            (key, crate::theme::is_dark(&ui().look.get()))
        }, move |(_, dark)| {
            let mut parts = col(16.0);
            parts.style = parts.style.with_width(FULL);
            match ui().font_search.get_untracked() {
                FontSearch::None => {}
                FontSearch::Running(query) => parts.add_child(waiting(&format!("Searching for {query}"))),
                FontSearch::Done(query, hits, silent) => parts.add_child(low(results(&query, &hits, &silent, *dark))),
            }
            parts.add_child(card(FillRole::PrimaryContainer).with_layout_style(inside()).with_child(local()));
            vec![Box::new(parts) as Box<dyn Widget>]
        })));
        content.add_child(stage.enter(full(), DynamicView::new(|| ui().own_fonts.get(), move |fonts| {
            if fonts.is_empty() { return Vec::new() }
            vec![Box::new(low(own(fonts))) as Box<dyn Widget>]
        })));
    })
}
