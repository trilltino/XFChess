//! Scales every egui screen with the window.
//!
//! Panels, fonts and buttons are laid out in fixed points (a 260-point side panel,
//! 12-point text). At 1280x720 that reads well; on a 1080p or 1440p window it is tiny
//! and the board is dwarfed, in a small window it crowds the board. egui's zoom factor
//! multiplies the OS scale for the whole context, so one number resizes the menus, the
//! HUD, the 2D board and every popup together.
//!
//! The 3D board follows through [`crate::game::systems::camera::fit_board_camera`],
//! which reads the same [`UiZoom`] to know how wide the side panels are.
//!
//! Touch screens scale differently. Window sizes there arrive in dp (about 1/160 inch),
//! so one point stays close to one dp and text keeps its physical size on every screen:
//! - Phones held sideways are only 360 to 450 dp tall. Android calls anything under
//!   480 dp "compact"; those screens get their own layout ([`is_compact`]).
//! - Tablets and unfolded phones (600 dp and up) use the desktop layout.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

/// The window size the layouts were designed at, in logical pixels.
const REFERENCE: Vec2 = Vec2::new(1280.0, 720.0);
const MIN_ZOOM: f32 = 0.8;
const MAX_ZOOM: f32 = 1.6;
/// Zoom moves in steps so dragging a window edge does not re-rasterise every glyph on
/// every pixel of travel.
const STEP: f32 = 0.05;

/// The phone layout's design size in dp: a small phone held sideways, minus the space a
/// camera cutout takes.
const COMPACT_REFERENCE: Vec2 = Vec2::new(720.0, 400.0);
/// Below this height in dp a touch screen gets the phone layout (Android's "compact"
/// height class, which is nearly every phone in landscape).
const COMPACT_MAX_HEIGHT: f32 = 480.0;
// Avoid enlarging controls beyond device dp on short landscape screens.
const COMPACT_ZOOM: (f32, f32) = (0.85, 1.0);
/// Tablets never shrink the desktop layout as far as a desktop window may.
const TABLET_MIN_ZOOM: f32 = 0.9;
/// Android's recommended minimum text size.
const MIN_TOUCH_TEXT: f32 = 12.0;

/// Whether the game is played with fingers. `XFCHESS_TOUCH_UI=1` turns the touch layout
/// on in a desktop build, so phone screens can be checked by resizing the window.
pub fn touch_ui() -> bool {
    static PREVIEW: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("XFCHESS_TOUCH_UI").is_some_and(|v| v == "1"));
    cfg!(target_os = "android") || *PREVIEW
}

fn compact_height(height: f32) -> bool {
    height > 0.0 && height < COMPACT_MAX_HEIGHT
}

/// Whether a window `height` logical pixels tall gets the phone layout.
pub fn is_compact_window(height: f32) -> bool {
    touch_ui() && compact_height(height)
}

/// Whether the screen egui is drawing on gets the phone layout.
pub fn is_compact(ctx: &egui::Context) -> bool {
    // Points times zoom is dp, whatever the zoom currently is.
    is_compact_window(ctx.viewport_rect().height() * ctx.zoom_factor())
}

/// A small text size, raised to a readable one on touch screens.
pub fn small(size: f32) -> f32 {
    if touch_ui() {
        size.max(MIN_TOUCH_TEXT)
    } else {
        size
    }
}

/// Screen edges covered by a camera cutout, in logical pixels.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct SafeArea {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// How much larger than designed the UI is drawn.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct UiZoom(pub f32);

impl Default for UiZoom {
    fn default() -> Self {
        Self(1.0)
    }
}

/// The zoom for a window of `width` x `height` logical pixels: the layout grows or
/// shrinks with whichever dimension is tighter, within sane bounds.
pub fn zoom_for(width: f32, height: f32) -> f32 {
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return 1.0;
    }
    let raw = (width / REFERENCE.x).min(height / REFERENCE.y);
    ((raw / STEP).round() * STEP).clamp(MIN_ZOOM, MAX_ZOOM)
}

/// The zoom for a touch screen of `width` x `height` dp.
pub fn touch_zoom_for(width: f32, height: f32) -> f32 {
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return 1.0;
    }
    if !compact_height(height) {
        return zoom_for(width, height).max(TABLET_MIN_ZOOM);
    }
    let raw = (width / COMPACT_REFERENCE.x).min(height / COMPACT_REFERENCE.y);
    ((raw / STEP).round() * STEP).clamp(COMPACT_ZOOM.0, COMPACT_ZOOM.1)
}

fn track_window_size(windows: Query<&Window, With<PrimaryWindow>>, mut zoom: ResMut<UiZoom>) {
    let Ok(window) = windows.single() else {
        return;
    };
    let fit = if touch_ui() { touch_zoom_for } else { zoom_for };
    let wanted = UiZoom(fit(window.width(), window.height()));
    // Only a real change touches the resource, so nothing downstream re-runs per frame.
    if *zoom != wanted {
        *zoom = wanted;
    }
}

fn apply_zoom(mut contexts: EguiContexts, zoom: Res<UiZoom>) {
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    if (ctx.zoom_factor() - zoom.0).abs() > f32::EPSILON {
        ctx.set_zoom_factor(zoom.0);
    }
    if touch_ui() && ctx.global_style().spacing.interact_size.y < TOUCH_TARGET.y {
        ctx.all_styles_mut(apply_touch_spacing);
    }
}

/// The smallest a default-sized control (checkbox, slider, text field) may be on a
/// touch screen, in points. Buttons the menus size themselves are unaffected.
const TOUCH_TARGET: egui::Vec2 = egui::vec2(44.0, 40.0);

/// Widen the hit areas egui uses by default so fingers can land on them.
pub fn apply_touch_spacing(style: &mut egui::Style) {
    style.spacing.interact_size = style.spacing.interact_size.max(TOUCH_TARGET);
    style.spacing.button_padding = style.spacing.button_padding.max(egui::vec2(8.0, 6.0));
    style.spacing.slider_width = style.spacing.slider_width.max(160.0);
    style.spacing.scroll.bar_width = style.spacing.scroll.bar_width.max(10.0);
}

/// Asks Android where the camera cutout is. It only moves when the screen does (a fold,
/// a rotation), so a slow poll is enough.
#[cfg(target_os = "android")]
fn track_cutout(
    time: Res<Time<Real>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut safe: ResMut<SafeArea>,
    mut next: Local<f64>,
) {
    let now = time.elapsed_secs_f64();
    if now < *next {
        return;
    }
    *next = now + 2.0;
    let Ok(window) = windows.single() else {
        return;
    };
    match crate::platform::android::cutout_insets() {
        Ok(pixels) => {
            let [left, top, right, bottom] = pixels.map(|p| p as f32 / window.scale_factor());
            let wanted = SafeArea {
                left,
                top,
                right,
                bottom,
            };
            if *safe != wanted {
                info!("[UI] screen cutout insets: {wanted:?}");
                *safe = wanted;
            }
        }
        Err(error) => {
            warn!("[UI] cutout lookup failed, not asking again: {error}");
            *next = f64::INFINITY;
        }
    }
}

/// egui keeps anchored windows and panels inside the safe area by itself.
fn feed_safe_area(
    safe: Res<SafeArea>,
    zoom: Res<UiZoom>,
    mut inputs: Query<&mut bevy_egui::EguiInput>,
) {
    let insets = egui::SafeAreaInsets(egui::epaint::MarginF32 {
        left: safe.left / zoom.0,
        right: safe.right / zoom.0,
        top: safe.top / zoom.0,
        bottom: safe.bottom / zoom.0,
    });
    for mut input in &mut inputs {
        input.safe_area_insets = Some(insets);
    }
}

pub struct ResponsiveUiPlugin;

impl Plugin for ResponsiveUiPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(target_os = "android")]
        app.add_systems(Update, track_cutout);
        app.init_resource::<UiZoom>()
            .init_resource::<SafeArea>()
            .add_systems(
                PreUpdate,
                feed_safe_area
                    .after(bevy_egui::EguiPreUpdateSet::ProcessInput)
                    .before(bevy_egui::EguiPreUpdateSet::BeginPass)
                    .run_if(touch_ui),
            )
            .add_systems(
                Update,
                track_window_size.before(crate::core::schedule::ApplySettings),
            )
            // The zoom takes effect on egui's next pass, so it is set before the screens draw.
            .add_systems(EguiPrimaryContextPass, apply_zoom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_design_size_is_drawn_as_designed() {
        assert_eq!(zoom_for(1280.0, 720.0), 1.0);
    }

    #[test]
    fn a_larger_window_scales_the_ui_up_to_a_limit() {
        assert_eq!(zoom_for(1920.0, 1080.0), 1.5);
        assert_eq!(zoom_for(3840.0, 2160.0), MAX_ZOOM);
    }

    #[test]
    fn a_small_window_shrinks_the_ui_but_not_below_readable() {
        assert!(zoom_for(1024.0, 576.0) < 1.0);
        assert_eq!(zoom_for(600.0, 400.0), MIN_ZOOM);
    }

    #[test]
    fn the_tighter_dimension_decides() {
        // A tall, narrow window is limited by its width, a wide, short one by its height.
        assert_eq!(zoom_for(1000.0, 2000.0), zoom_for(1000.0, 720.0));
        assert_eq!(zoom_for(3000.0, 720.0), zoom_for(1280.0, 720.0));
    }

    /// Landscape sizes in dp at each device's default display size, computed from its
    /// resolution and usual density.
    const PHONES: [(&str, f32, f32); 7] = [
        ("small 16:9 phone", 640.0, 360.0),
        ("Galaxy S23 / S24 / S25", 780.0, 360.0),
        ("Galaxy S25 Ultra", 892.0, 412.0),
        ("Pixel 10", 923.0, 411.0),
        ("Solana Seeker", 890.0, 400.0),
        ("Galaxy Z Flip", 960.0, 411.0),
        ("Galaxy Z Fold, closed", 960.0, 411.0),
    ];
    const TABLETS: [(&str, f32, f32); 6] = [
        ("Galaxy Z Fold 7, open", 832.0, 750.0),
        ("Pixel 10 Pro Fold, open", 882.0, 851.0),
        ("8 inch tablet", 1005.0, 600.0),
        ("Pixel Tablet", 1280.0, 800.0),
        ("OnePlus Pad 3", 1292.0, 914.0),
        ("Galaxy Tab S11 Ultra", 1480.0, 924.0),
    ];

    #[test]
    fn phones_get_the_phone_layout_at_a_readable_size() {
        for (name, width, height) in PHONES {
            assert!(compact_height(height), "{name}");
            let zoom = touch_zoom_for(width, height);
            // 12-point text stays above 10 dp and a 44-point row above 39 dp.
            assert!((0.9..=1.0).contains(&zoom), "{name}: {zoom}");
            // The layout is designed for 720x360 points and always gets nearly that.
            assert!(width / zoom >= 700.0 && height / zoom >= 340.0, "{name}");
        }
    }

    #[test]
    fn tablets_and_open_foldables_get_the_desktop_layout() {
        for (name, width, height) in TABLETS {
            assert!(!compact_height(height), "{name}");
            let zoom = touch_zoom_for(width, height);
            assert!((TABLET_MIN_ZOOM..=1.3).contains(&zoom), "{name}: {zoom}");
            // The tallest menu panel (600 points) fits.
            assert!(height / zoom >= 600.0, "{name}");
        }
    }

    #[test]
    fn a_desktop_build_is_not_a_touch_screen() {
        assert!(!is_compact_window(360.0));
        assert_eq!(small(9.0), 9.0);
    }

    #[test]
    fn dragging_a_window_edge_does_not_change_the_zoom_every_pixel() {
        assert_eq!(zoom_for(1500.0, 900.0), zoom_for(1503.0, 900.0));
    }

    #[test]
    fn touch_spacing_only_ever_grows_hit_areas() {
        let mut style = egui::Style::default();
        apply_touch_spacing(&mut style);
        assert!(style.spacing.interact_size.y >= TOUCH_TARGET.y);
        assert!(style.spacing.interact_size.x >= TOUCH_TARGET.x);
        let mut roomy = egui::Style::default();
        roomy.spacing.interact_size = egui::vec2(80.0, 60.0);
        apply_touch_spacing(&mut roomy);
        assert_eq!(roomy.spacing.interact_size, egui::vec2(80.0, 60.0));
    }

    #[test]
    fn a_degenerate_window_leaves_the_ui_alone() {
        assert_eq!(zoom_for(0.0, 0.0), 1.0);
        assert_eq!(zoom_for(f32::NAN, 720.0), 1.0);
        assert_eq!(touch_zoom_for(0.0, 360.0), 1.0);
        assert_eq!(touch_zoom_for(f32::NAN, 360.0), 1.0);
    }
}
