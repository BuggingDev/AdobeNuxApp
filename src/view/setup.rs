//! Setup: where things come from and go to, versions, disks and storage.

use super::*;
use crate::app::Pick;
use crate::system;

fn installer(kind: usize) -> FlexContainer {
    let f = ui().fields;
    let (source, about) = if kind == 0 { ("Premiere Pro folder, ZIP or Set-up.exe", "From a licensed Windows installation.") }
        else { ("Support Files folder or ZIP", "From a licensed Windows installation of After Effects.") };
    col(12.0).with_child(heading(icons::INSTALL_DESKTOP, "Install", about))
        .with_child(row(8.0).with_child(grow(FlexContainer::col()).with_child(setup_field(source, f.source)))
            .with_child(Md3IconButton::new(icons::DESCRIPTION, "Choose a file").with_tooltip("Choose a file").with_on_click(|| app::pick(Pick::Source)))
            .with_child(Md3IconButton::new(icons::FOLDER_OPEN, "Choose a folder").with_tooltip("Choose a folder").with_on_click(|| app::pick(Pick::SourceFolder))))
        .with_child(setup_field("Installer options", f.options))
        .with_child(DynamicView::new(|| ui().install().repo_missing, move |missing| {
            // Without the project there is nothing to install with.
            vec![Box::new(wrap(8.0).with_child(if *missing { job_button(format!("Get {}", app::APP_NAMES[kind]), icons::DOWNLOAD, ButtonVariant::Filled, app::clone_repo) }
                else { job_button("Install", icons::ROCKET_LAUNCH, ButtonVariant::Filled, app::install) }))]
        }))
}

fn both() -> FlexContainer {
    col(12.0).with_child(heading(icons::LINK, "Both editors", "Installs what is missing and connects them with NuxLink."))
        .with_child(muted("Shared: one Wine and one Windows folder, less disk. Separate: each has its own.", TypeRole::BodySmall))
        .with_child(wrap(8.0)
            .with_child(job_button("Set up shared", icons::LINK, ButtonVariant::Tonal, || app::setup_both(true)))
            .with_child(job_button("Set up separate", icons::SWAP_HORIZ, ButtonVariant::Text, || app::setup_both(false))))
}

fn places(kind: usize) -> FlexContainer {
    let f = ui().fields;
    let disks = DynamicView::new(|| ui().disks.get(), |disks| {
        let mut chips = wrap(8.0);
        for disk in disks {
            let path = disk.path.clone();
            chips.add_child(Md3Chip::new(disk.label.clone()).with_leading_icon(icons::STORAGE).with_on_click(move || app::choose_disk(path.clone())));
        }
        vec![Box::new(chips)]
    });
    col(12.0).with_child(heading(icons::FOLDER_OPEN, "Places", "A disk chip moves the install folder there for the next install."))
        .with_child(setup_field("Install folder", f.home)).with_child(disks)
        .with_child(setup_field("Repository", f.repo))
        .with_child(setup_field(if kind == 0 { "Extra plug-in folder (--ext-location)" } else { "Extra plug-in folder (--plugins)" }, f.ext))
        .with_child(setup_field("Menu icon", f.icon))
}

fn license() -> FlexContainer {
    let status = DynamicView::new(|| ui().license_status.get(), |s| {
        if s.is_empty() { return Vec::new() }
        vec![Box::new(muted(s.clone(), TypeRole::BodySmall)) as Box<dyn Widget>]
    });
    col(12.0).with_child(heading(icons::BUILD, "License Fix", "Takes the newest release of a GitHub repository and runs it."))
        .with_child(field("GitHub repository, for example https://github.com/owner/repo", ui().license_url)
            .with_on_submit(|_| app::license_fix()).with_on_blur(|| app::save_license_url()))
        .with_child(wrap(8.0)
            .with_child(field_button("Download and run", icons::DOWNLOAD, ButtonVariant::Filled, ui().license_url, app::license_fix)))
        .with_child(status)
}

fn versions() -> FlexContainer {
    let list = DynamicView::new(|| ui().versions.get(), |versions| {
        let mut out = col(4.0);
        for version in versions.iter().take(12) {
            let go = version.clone();
            let mut item = row(12.0).with_child(icon(icons::COMMIT, ColorRole::OnSurfaceVariant, 20.0))
                .with_child(grow(col(0.0)).with_child(line(version.label.clone(), TypeRole::BodyMedium))
                    .with_child(line(version.detail.clone(), TypeRole::BodySmall).with_color_role(ColorRole::OnSurfaceVariant)));
            item.style.min_height = CssValue::Dp(48.0);
            if !version.label.ends_with("(current)") { item.add_child(job_button("Switch", icons::HISTORY, ButtonVariant::Text, move || app::switch_version(go.clone()))) }
            out.add_child(item);
        }
        vec![Box::new(out)]
    });
    col(12.0).with_child(heading(icons::HISTORY, "Versions", Prop::derived(|| ui().version_info.get())))
        .with_child(DynamicView::new(|| ui().version_info.with(|v| v.contains("detached")), |old| {
            if !old { return Vec::new() }
            vec![Box::new(wrap(8.0).with_child(job_button("Back to the latest", icons::UPDATE, ButtonVariant::Tonal, app::switch_latest))) as Box<dyn Widget>]
        }))
        .with_child(list)
}

fn storage() -> FlexContainer {
    let list = DynamicView::new(|| ui().folders.get(), |folders| {
        let Some(folders) = folders else { return vec![Box::new(waiting("Measuring")) as Box<dyn Widget>] };
        let total: u64 = folders.iter().map(|f| f.bytes).sum();
        let mut out = col(10.0).with_child(text(system::size(total), TypeRole::HeadlineSmall));
        for folder in folders.iter().filter(|f| f.bytes > 1_000_000).take(8) {
            let path = folder.path.display().to_string();
            let share = (folder.bytes as f64 / total.max(1) as f64) as f32;
            out.add_child(row(12.0)
                .with_child(grow(col(4.0))
                    .with_child(row(8.0).with_child(grow(FlexContainer::col()).with_child(line(folder.name.clone(), TypeRole::BodyMedium)))
                        .with_child(muted(system::size(folder.bytes), TypeRole::LabelMedium)))
                    .with_child(Md3LinearProgressIndicator::determinate(folder.name.clone(), share)))
                .with_child(Md3IconButton::new(icons::FOLDER_OPEN, "Open").with_on_click(move || app::open_folder(&path))));
        }
        vec![Box::new(out)]
    });
    col(12.0).with_child(heading(icons::STORAGE, "Storage", "Folders of this editor."))
        .with_child(list)
        .with_child(DynamicView::new(|| ui().old_logs.get(), |count| {
            if *count == 0 { return Vec::new() }
            vec![Box::new(button(format!("Clean {count} old logs"), icons::CLEANING_SERVICES, ButtonVariant::Tonal, app::clean_logs)) as Box<dyn Widget>]
        }))
}

pub fn build() -> Box<dyn Widget> {
    let kind = ui().app.get_untracked();
    Stage::new().scrolling("Setup", format!("{} and where it lives.", EDITORS[kind]), vec![editor_switch()], |stage, content| {
        let part = |child: FlexContainer| card(FillRole::ContainerLow).with_layout_style(inside()).with_child(child);
        // Setting up both at once is for whoever does not have both yet.
        if !app::both_ready() { content.add_child(stage.enter(full(), part(both()))) }
        let mut cards = grid();
        for child in [installer(kind), places(kind), storage(), versions(), license()] { cards.add_child(stage.enter(cell(380.0), part(child))) }
        content.add_child(cards);
    })
}
