//! Host capabilities shared by the Bevy client.
//!
//! Platform-specific APIs belong here. Feature code consumes these paths and
//! capabilities instead of selecting Android or desktop implementations itself.

use bevy::prelude::*;
use std::sync::OnceLock;
pub use xfchess_platform_api::{
    PlatformCapabilities, PlatformPaths, WalletIntegration, WalletSignRequest, WalletSignResponse,
};

#[cfg(target_os = "android")]
pub mod android;
pub mod back_button;
#[cfg(not(target_os = "android"))]
mod desktop;
pub mod native_login;
pub mod native_wallet;
pub mod soft_keyboard;
pub mod wallet_session;

static PATHS: OnceLock<PlatformPaths> = OnceLock::new();

pub fn paths() -> &'static PlatformPaths {
    PATHS.get_or_init(imp::detect_paths)
}

pub fn capabilities() -> PlatformCapabilities {
    imp::capabilities()
}

#[cfg(target_os = "android")]
use android as imp;
#[cfg(not(target_os = "android"))]
use desktop as imp;

pub struct PlatformPlugin;

#[derive(Resource, Debug, Clone)]
pub struct HostPaths(pub PlatformPaths);

#[derive(Resource, Debug, Clone, Copy)]
pub struct HostCapabilities(pub PlatformCapabilities);

impl Plugin for PlatformPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(HostPaths(paths().clone()))
            .insert_resource(HostCapabilities(capabilities()));

        #[cfg(target_os = "android")]
        app.add_systems(
            PreUpdate,
            (
                back_button::back_as_escape.after(bevy::input::InputSystems),
                soft_keyboard::soft_keyboard_bridge
                    .in_set(bevy_egui::EguiInputSet::ReadBevyMessages),
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_plugin_exposes_host_contract() {
        let mut app = App::new();
        app.add_plugins(PlatformPlugin);
        assert!(app.world().contains_resource::<HostPaths>());
        assert!(app.world().contains_resource::<HostCapabilities>());
    }

    /// Android rebuilds an activity on any configuration change it is not told the app
    /// handles itself, and Bevy cannot survive the rebuild: a dark mode switch or a font
    /// size change would end a running game. Bevy's own Android example lists these.
    #[test]
    fn android_activity_handles_every_configuration_change() {
        const MANIFEST: &str =
            include_str!("../../../../apps/android/app/src/main/AndroidManifest.xml");
        let Some(start) = MANIFEST.find("android:configChanges=\"") else {
            panic!("the activity no longer declares configChanges");
        };
        let declared = &MANIFEST[start + "android:configChanges=\"".len()..];
        let declared: Vec<&str> = declared
            .split('"')
            .next()
            .unwrap_or_default()
            .split('|')
            .collect();
        for needed in [
            "layoutDirection",
            "locale",
            "orientation",
            "keyboardHidden",
            "screenSize",
            "smallestScreenSize",
            "density",
            "keyboard",
            "navigation",
            "screenLayout",
            "uiMode",
        ] {
            assert!(
                declared.contains(&needed),
                "AndroidManifest.xml configChanges lacks {needed}"
            );
        }
    }
}
