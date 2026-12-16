// Export local game, crash, error, and wallet logs to a user-selected text file.
// No upload occurs. Desktop only because Android has no rfd backend.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy::prelude::*;

// Bound each daily log tail to keep exported support bundles small.
const LOG_TAIL_LINES: usize = 4000;

// How many newest daily files (game.log.YYYY-MM-DD) to include.
const NEWEST_DAILY_FILES: usize = 2;

/// The Settings panel's log export: the button sets `export_requested`;
/// [`run_requested_export`] shows the save dialog and records the outcome.
#[derive(Resource, Default)]
pub struct SupportBundleUi {
    pub export_requested: bool,
    pub status: Option<String>,
    pub error: Option<String>,
}

fn unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn read_if_exists(path: &PathBuf) -> Option<String> {
    if !path.exists() {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    let total = text.lines().count();
    let skip = total.saturating_sub(max_lines);
    let mut seen = 0;
    let mut out = String::new();
    for line in text.lines() {
        seen += 1;
        if seen > skip {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn list_files(dir: &Path, pred: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    if !dir.exists() {
        return Vec::new();
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(iter) => iter,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(entry) = entry.ok() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if pred(&name) {
            out.push(entry.path());
        }
    }
    out
}

/// The newest n daily logs, given filenames sorted oldest first.
fn newest_n(mut files: Vec<PathBuf>, n: usize) -> Vec<PathBuf> {
    files.split_off(files.len().saturating_sub(n))
}

/// Appends every crash report + recovered-errors file, plus (optionally) the
/// newest daily game/bridge logs, from `dir`, each snip-cut to a bounded tail.
fn append_dir_sections(out: &mut String, dir: &Path, include_game: bool) {
    let mut ordered: Vec<PathBuf> = Vec::new();

    if include_game {
        let mut game_logs = list_files(dir, |n| n.starts_with("game.log."));
        game_logs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        ordered.extend(newest_n(game_logs, NEWEST_DAILY_FILES));
    }

    let mut bridge_logs = list_files(dir, |n| n.starts_with("wallet-bridge.log."));
    bridge_logs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    ordered.extend(newest_n(bridge_logs, NEWEST_DAILY_FILES));

    let mut crashes = list_files(dir, |n| n.starts_with("crash_"));
    crashes.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    for path in crashes {
        ordered.push(path);
    }

    for path in ordered {
        let Some(text) = read_if_exists(&path) else {
            continue;
        };
        let body = tail_lines(&text, LOG_TAIL_LINES);
        let title = path.display().to_string();
        out.push('\n');
        out.push_str(&title);
        out.push('\n');
        out.push_str(&"=".repeat(title.len()));
        out.push('\n');
        out.push_str(&body);
        out.push('\n');
    }

    let recovered = dir.join("recovered_errors.log");
    if let Some(text) = read_if_exists(&recovered) {
        let title = recovered.display().to_string();
        out.push('\n');
        out.push_str(&title);
        out.push('\n');
        out.push_str(&"=".repeat(title.len()));
        out.push('\n');
        out.push_str(&text);
        out.push('\n');
    }
}
fn build_header(log_dir: &Path) -> String {
    #[cfg(debug_assertions)]
    let build = "debug";
    #[cfg(not(debug_assertions))]
    let build = "release";

    let profile = crate::multiplayer::network::identity::load_active_profile()
        .unwrap_or_else(|| "(none)".to_string());

    let mut out = String::new();
    out.push_str("XFChess support bundle\n");
    out.push_str("======================\n");
    out.push_str(&format!("Generated (unix seconds): {}\n", unix_ts()));
    out.push_str(&format!(
        "Version: {}\n",
        crate::core::update_check::CURRENT_VERSION
    ));
    out.push_str(&format!(
        "OS: {}  |  Arch: {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!("Build: {}\n", build));
    out.push_str(&format!("Profile: {}\n", profile));
    out.push_str(&format!("Log folder: {}\n", log_dir.display()));
    out.push_str(
        "======================\n\
         Search for [GAME-START] and [GAME-END] lines to cut around a single\n\
         reported game — online games carry their numeric game_id there.\n",
    );
    out
}

/// Writes the support bundle to `dest`. Returns a player-facing error message
/// on failure (e.g. a non-writable pick).
pub fn write_support_bundle(dest: &PathBuf) -> Result<(), String> {
    let log_dir = crate::multiplayer::network::identity::log_dir();

    // Include wallet-bridge logs from the app-data folder when it differs from the active profile.
    #[cfg(not(target_os = "android"))]
    let base_dir = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("xfchess")
        .join("logs");
    #[cfg(target_os = "android")]
    let base_dir = log_dir.clone();

    let mut out = String::new();
    out.push_str(&build_header(&log_dir));

    if base_dir == log_dir {
        append_dir_sections(&mut out, &log_dir, true);
    } else {
        // Game + crash logs from the profile folder, wallet-bridge from base.
        append_dir_sections(&mut out, &log_dir, true);
        append_dir_sections(&mut out, &base_dir, false);
    }

    let Ok(mut file) = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(dest)
    else {
        return Err(format!(
            "Could not create {} — pick a writable folder.",
            dest.display()
        ));
    };
    let _ = writeln!(file, "{}", out);
    Ok(())
}

/// Saves a bundle through the desktop file dialog once the Settings panel asks for
/// one. Runs outside the egui pass, so the native dialog never blocks UI drawing.
#[cfg(not(target_os = "android"))]
pub fn run_requested_export(mut ui: ResMut<SupportBundleUi>) {
    ui.export_requested = false;
    ui.status = None;
    ui.error = None;
    let default_dir = crate::multiplayer::network::identity::active_profile_dir();
    let picked = rfd::FileDialog::new()
        .set_title("Export XFChess Logs")
        .set_file_name(format!("xfchess-logs-{}.txt", unix_ts()))
        .set_directory(&default_dir)
        .save_file();
    let Some(path) = picked else { return };
    match write_support_bundle(&path) {
        Ok(()) => {
            ui.status = Some(format!("Saved to {}", path.display()));
            info!("[support] Support bundle saved to {}", path.display());
        }
        Err(e) => {
            ui.error = Some(e.clone());
            warn!("[support] Support bundle export failed: {e}");
        }
    }
}
