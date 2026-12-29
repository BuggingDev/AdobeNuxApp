//! NuxLink: whether the editors are connected, what was sent, shared effects, Blender, Influx.

use super::*;
use crate::app::Pick;
use crate::nuxlink::{Blender, Influx, Link, NuxLink, Transfer};

/// The two editors with the state of their link between them.
fn state(link: Link) -> Md3Card {
    let picture = |kind: usize| Md3Image::new(ImageSource::png(PICTURES[kind])).with_size(56.0, 56.0)
        .with_shape(ShapeCorner::Large).with_fit(Fit::Cover).with_alt(EDITORS[kind]);
    let on = ColorRole::OnPrimaryContainer;
    let (title, about) = match link {
        Link::On => ("Connected", "Open the NuxLink panel from the Window menu of each editor."),
        Link::Off => ("Not connected", "Adds the NuxLink panel to both editors."),
        Link::Broken => ("The link is broken", "A folder moved or a panel is missing. Repair connects them again."),
        Link::Unavailable => ("Needs both editors", "Install Premiere Pro and After Effects first."),
    };
    let editors = row(12.0).with_child(picture(0)).with_child(icon(icons::LINK, on, 28.0)).with_child(picture(1));
    let words = share(col(2.0), 240.0).with_child(text(title, TypeRole::TitleLarge).with_color_role(on).with_heading_level(2))
        .with_child(text(about, TypeRole::BodyMedium).with_color_role(on));
    let action = match link {
        Link::On => job_button("Disconnect", icons::LINK_OFF, ButtonVariant::Text, app::disconnect_nuxlink),
        Link::Off => job_button("Connect", icons::LINK, ButtonVariant::Filled, || app::connect_nuxlink(false)),
        Link::Broken => job_button("Repair", icons::BUILD, ButtonVariant::Filled, || app::connect_nuxlink(false)),
        Link::Unavailable => button("Set up", icons::ROCKET_LAUNCH, ButtonVariant::Filled, || app::open_page(Page::Setup)),
    };
    card(FillRole::PrimaryContainer).with_layout_style(full().with_padding_all(20.0))
        .with_child(wrap(20.0).with_child(editors).with_child(words).with_child(action))
}

fn steps() -> FlexContainer {
    let mut list = col(14.0);
    for (n, title, about) in [
        ("1", "Link from Premiere Pro", "Save the project and select clips. In Window > Extensions > NuxLink, press Replace with a live After Effects composition."),
        ("2", "Edit in After Effects", "The composition appears by itself, with motion, speed and effects. Each change shows in Premiere Pro without a render."),
        ("3", "Or render", "Press Send for Blender, and Keep Premiere up to date there. To play without After Effects, render back and press Import finished renders."),
    ] {
        let style = FlexDivStyle::center().with_width(CssValue::Dp(32.0)).with_height(CssValue::Dp(32.0)).with_flex_shrink(0.0);
        let number = Md3Card::new(CardVariant::Filled).with_hover_lift(false).with_layout_style(style)
            .with_style(StyleOverride::NONE.fill(FillRole::SecondaryContainer).corner(CornerRole::Full))
            .with_child(text(n, TypeRole::LabelLarge).with_color_role(ColorRole::OnSecondaryContainer));
        let mut step = row(14.0).with_child(number).with_child(grow(col(2.0)).with_child(text(title, TypeRole::BodyLarge)).with_child(muted(about, TypeRole::BodySmall)));
        step.style = step.style.with_align_items(AlignItems::FlexStart);
        list.add_child(step);
    }
    col(16.0).with_child(heading(icons::ROUTE, "How it works", "Everything stays on this computer.")).with_child(list)
}

fn sent(transfers: &[Transfer], folder: &str, blender: bool) -> FlexContainer {
    let folder = folder.to_string();
    let ready = transfers.iter().filter(|t| t.rendered || t.live).count();
    let mut list = col(4.0);
    for t in transfers {
        let place = t.folder.clone();
        let (path, role) = if t.live { (icons::LINK, ColorRole::Primary) } else if t.rendered { (icons::CHECK_CIRCLE, ColorRole::Primary) } else { (icons::HOURGLASS_EMPTY, ColorRole::OnSurfaceVariant) };
        let mut item = row(12.0).with_child(icon(path, role, 22.0))
            .with_child(grow(col(0.0)).with_child(line(t.name.clone(), TypeRole::BodyMedium))
                .with_child(line(format!("{}, {}", if t.live { "Live in After Effects" } else if t.rendered { "Rendered" } else { "Waiting for After Effects or Blender" }, t.detail), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant)));
        if blender {
            let job = t.id.clone();
            item.add_child(Md3IconButton::new(icons::DEPLOYED_CODE, format!("Open {} in Blender", t.name)).with_tooltip("Open in Blender").with_on_click(move || app::open_in_blender(&job)));
        }
        item.add_child(Md3IconButton::new(icons::FOLDER_OPEN, format!("Open the folder of {}", t.name)).with_tooltip("Open its folder").with_on_click(move || app::open_folder(&place)));
        list.add_child(item);
    }
    col(12.0).with_child(row(8.0).with_child(grow(FlexContainer::col()).with_child(heading(icons::MOVIE, "Sent clips", format!("{ready} of {} linked or rendered.", transfers.len()))))
            .with_child(Md3IconButton::new(icons::FOLDER_OPEN, "Open the folder of all").with_tooltip("Open the folder").with_on_click(move || app::open_folder(&folder))))
        .with_child(list)
}

fn effects(count: usize) -> FlexContainer {
    let about = match count { 0 => "Lets each editor use the effects of the other.".to_string(), 1 => "1 effect folder is shared.".into(), n => format!("{n} effect folders are shared.") };
    col(12.0).with_child(heading(icons::AUTO_AWESOME, "Shared effects", about))
        .with_child(wrap(8.0).with_child(job_button(if count == 0 { "Share effects" } else { "Share new effects" }, icons::LINK, ButtonVariant::Tonal, || app::connect_nuxlink(true))))
}

fn blender(state: Blender) -> FlexContainer {
    let about = if state == Blender::On { "Press N in the 3D view and open the NuxLink tab." }
        else { "Opens the sent clips behind a 3D scene and renders back to Premiere Pro. Needs Blender 4.2 or newer." };
    let action = match state {
        Blender::Missing => button("Get Blender", icons::OPEN_IN_NEW, ButtonVariant::Text, || app::open_link("https://www.blender.org/download/")),
        Blender::Off => job_button("Add to Blender", icons::LINK, ButtonVariant::Tonal, app::add_to_blender),
        Blender::On => job_button("Remove", icons::DELETE, ButtonVariant::Tonal, app::remove_from_blender),
    };
    col(12.0).with_child(heading(icons::DEPLOYED_CODE, "Blender", about)).with_child(wrap(8.0).with_child(action))
}

fn influx(state: Influx) -> FlexContainer {
    let about = match state {
        Influx::Missing => "Autokroma's importer for more video formats, in both editors. Optional and experimental.",
        Influx::Managed => "Installed in the editors.",
        Influx::Foreign => "Installed by its own installer, which also removes it.",
    };
    let mut out = col(12.0).with_child(heading(icons::MOVIE, "Influx", about));
    match state {
        Influx::Missing => out.add_child(wrap(8.0)
            .with_child(job_button("Choose the package", icons::DOWNLOAD, ButtonVariant::Tonal, || app::pick(Pick::Influx)))
            .with_child(button("Get it from Autokroma", icons::OPEN_IN_NEW, ButtonVariant::Text, || app::open_link("https://www.autokroma.com/Influx/Download")))),
        Influx::Managed => out.add_child(wrap(8.0).with_child(job_button("Remove", icons::DELETE, ButtonVariant::Tonal, app::remove_influx))),
        Influx::Foreign => {}
    }
    out
}

fn parts(found: &NuxLink) -> Box<dyn Widget> {
    let stage = Stage::new();
    let part = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
    let mut out = col(16.0);
    out.style = out.style.with_width(FULL);
    out.add_child(stage.enter(full(), state(found.link)));
    let mut cards = grid();
    if found.link != Link::Unavailable { cards.add_child(stage.enter(cell(380.0), part(steps()))) }
    if !found.transfers.is_empty() { cards.add_child(stage.enter(cell(380.0), part(sent(&found.transfers, &found.folder, found.blender == Blender::On)))) }
    // Premiere Pro reaches the clips' folder only while connected.
    if found.link == Link::On || found.blender == Blender::On { cards.add_child(stage.enter(cell(380.0), part(blender(found.blender)))) }
    // One Wine prefix has one effects folder already.
    if found.link == Link::On && !found.shared { cards.add_child(stage.enter(cell(380.0), part(effects(found.effects)))) }
    if found.link != Link::Unavailable { cards.add_child(stage.enter(cell(380.0), part(influx(found.influx)))) }
    out.add_child(cards);
    Box::new(stage.scope.view(out).with_layout_style(full()))
}

pub fn build() -> Box<dyn Widget> {
    Stage::new().scrolling("NuxLink", "Sends clips from Premiere Pro to After Effects or Blender and brings the renders back.", Vec::new(), |_, content| {
        content.add_child(DynamicView::new(|| ui().nuxlink.get(), |found| vec![match found {
            Some(found) => parts(found),
            None => Box::new(waiting("Looking at the editors")) as Box<dyn Widget>,
        }]));
    })
}
