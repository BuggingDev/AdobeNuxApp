//! Material You: one seed color makes the whole scheme.

use std::cell::Cell;

use iron_engine_ui::design::color::{Argb, ContrastLevel, Variant};
use iron_engine_ui::design::motion::MotionScheme;
use iron_engine_ui::design::MotionPolicy;
use iron_engine_ui::prelude::*;

use crate::app::{on_main, ui};
use crate::backend::{ColorSource, Look};

/// Premiere Pro and After Effects.
const EDITOR_SEEDS: [u32; 2] = [0x7a6cff, 0xb45cff];
/// Colors to pick from.
pub const PALETTE: [(&str, u32); 10] = [
    ("Violet", 0x6750a4), ("Blue", 0x3f6fe0), ("Cyan", 0x0088a8), ("Teal", 0x00897b), ("Green", 0x3f8f3a),
    ("Lime", 0x84a100), ("Amber", 0xd09000), ("Orange", 0xe0661a), ("Red", 0xd0393e), ("Pink", 0xd0428c),
];
const VARIANTS: [Variant; 6] = [Variant::TonalSpot, Variant::Vibrant, Variant::Expressive,
    Variant::Fidelity, Variant::Neutral, Variant::Monochrome];
pub const VARIANT_NAMES: [&str; 6] = ["Tonal", "Vibrant", "Expressive", "Faithful", "Quiet", "Mono"];

thread_local! {
    /// The desktop's dark mode and accent color.
    static DESKTOP: Cell<(Option<bool>, Option<u32>)> = const { Cell::new((None, None)) };
}

pub fn argb(rgb: u32) -> Argb { Argb::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8) }

pub fn set_desktop(dark: Option<bool>, accent: Option<u32>) { DESKTOP.set((dark, accent)) }

pub fn accent() -> Option<u32> { DESKTOP.get().1 }

pub fn is_dark(look: &Look) -> bool {
    match look.mode { 1 => false, 2 => true, _ => DESKTOP.get().0.unwrap_or(true) }
}

/// The seed of a color source, and a stand-in where the desktop says nothing.
pub fn seed(look: &Look, app: usize, wallpaper: &[u32]) -> u32 {
    let accent = accent().unwrap_or(EDITOR_SEEDS[app]);
    match look.source {
        ColorSource::Wallpaper => wallpaper.first().copied().unwrap_or(accent),
        ColorSource::Accent => accent,
        ColorSource::Editor => EDITOR_SEEDS[app],
        ColorSource::Picked => look.picked,
    }
}

pub fn variant(look: &Look) -> Variant { VARIANTS[look.variant] }

fn metrics(look: &Look) -> UiMetrics {
    UiMetrics::new(look.text_percent as f32 / 100.0, UiDensity::default()).unwrap_or_default()
}

fn contrast(look: &Look) -> ContrastLevel {
    if look.high_contrast { ContrastLevel::High } else { ContrastLevel::Standard }
}

fn motion(look: &Look) -> MotionPolicy {
    if look.reduce_motion { MotionPolicy::Reduced } else { MotionPolicy::FollowSystem }
}

/// The theme of the first frame, so the window opens in its final colors.
pub fn first(look: &Look, app: usize, wallpaper: &[u32]) -> (ThemeManager, UiMetrics) {
    let mut config = DesignConfig::material3()
        .with_seed(argb(seed(look, app, wallpaper)))
        .with_variant(variant(look))
        .with_contrast(contrast(look))
        .with_motion(MotionScheme::Expressive)
        .with_motion_policy(motion(look));
    config = config.with_dark(is_dark(look));
    (ThemeManager::from_config(config).unwrap_or_default(), metrics(look))
}

/// Brings the window to the chosen look; the colors fade.
pub fn apply() {
    let look = ui().look.get();
    let seed = argb(seed(&look, ui().app.get(), &ui().wallpaper.get()));
    let dark = is_dark(&look);
    on_main(move |ctx| {
        ctx.set_seed_variant(seed, variant(&look));
        ctx.set_dark_mode(dark);
        ctx.set_contrast(contrast(&look));
        ctx.set_motion_policy(motion(&look));
        ctx.set_ui_metrics(metrics(&look));
    });
}
