use crate::core::net_task::{Pending, Poll};
use bevy::prelude::*;
use std::path::PathBuf;
use std::time::Duration;

pub const CURRENT_VERSION: &str = match option_env!("XFCHESS_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/trilltino/XFChess/releases/latest";

pub const RELEASES_URL: &str = "https://github.com/trilltino/XFChess/releases";
pub const INSTALL_GUIDE_URL: &str =
    "https://github.com/trilltino/XFChess/blob/main/INSTALLATION.md";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
    ChromeOs,
    Android,
}

impl Platform {
    /// The downloads the update panel lists: the desktop installers on a computer, the
    /// APK on a phone.
    pub fn downloads() -> &'static [Platform] {
        if cfg!(target_os = "android") {
            &[Platform::Android]
        } else {
            &[
                Platform::Windows,
                Platform::MacOs,
                Platform::Linux,
                Platform::ChromeOs,
            ]
        }
    }

    /// The platform name the backend keys its client policy by.
    pub fn id(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::MacOs => "macos",
            Platform::Linux => "linux",
            Platform::ChromeOs => "chromeos",
            Platform::Android => "android",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Platform::Windows => "Windows",
            Platform::MacOs => "macOS",
            Platform::Linux => "Linux",
            Platform::ChromeOs => "Chrome OS",
            Platform::Android => "Android",
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Platform::Windows => "Installer (.exe)",
            Platform::MacOs => "Disk image (.dmg)",
            Platform::Linux => "Archive (.tar.gz)",
            Platform::ChromeOs => "Crostini archive (.tar.gz)",
            Platform::Android => "App package (.apk)",
        }
    }

    /// The download's icon, if it has one.
    pub fn icon_path(self) -> Option<&'static str> {
        match self {
            Platform::Windows => Some("assets/branding/platforms/windows.png"),
            Platform::MacOs => Some("assets/branding/platforms/macos.png"),
            Platform::Linux => Some("assets/branding/platforms/linux.png"),
            // Chrome OS uses the Linux artifact with its own download icon.
            Platform::ChromeOs => Some("assets/branding/platforms/chromeos.png"),
            Platform::Android => None,
        }
    }

    fn matches_asset(self, name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        match self {
            Platform::Windows => n.starts_with("xfchess-setup-") && n.ends_with(".exe"),
            Platform::MacOs => n.starts_with("xfchess-") && n.ends_with(".dmg"),
            Platform::Linux => n.starts_with("xfchess-linux-") && n.ends_with(".tar.gz"),
            Platform::ChromeOs => n.starts_with("xfchess-chromeos-") && n.ends_with(".tar.gz"),
            Platform::Android => n.starts_with("xfchess-android-") && n.ends_with(".apk"),
        }
    }

    pub fn current() -> Option<Self> {
        if cfg!(target_os = "android") {
            Some(Platform::Android)
        } else if cfg!(target_os = "windows") {
            Some(Platform::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Platform::MacOs)
        } else if cfg!(target_os = "linux") {
            Some(if running_on_chrome_os() {
                Platform::ChromeOs
            } else {
                Platform::Linux
            })
        } else {
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn running_on_chrome_os() -> bool {
    std::path::Path::new("/dev/.cros_milestone").exists()
        || std::env::var_os("SOMMELIER_VERSION").is_some()
}

#[cfg(not(target_os = "linux"))]
fn running_on_chrome_os() -> bool {
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

impl ReleaseAsset {
    pub fn size_label(&self) -> String {
        if self.size == 0 {
            return String::new();
        }
        let mb = self.size as f64 / 1_048_576.0;
        if mb >= 1024.0 {
            format!("{:.1} GB", mb / 1024.0)
        } else {
            format!("{mb:.0} MB")
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub page_url: String,
    pub published_at: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseInfo {
    pub fn asset_for(&self, platform: Platform) -> Option<&ReleaseAsset> {
        self.assets.iter().find(|a| platform.matches_asset(&a.name))
    }

    pub fn download_url_for(&self, platform: Platform) -> &str {
        self.asset_for(platform)
            .map(|a| a.url.as_str())
            .unwrap_or(&self.page_url)
    }

    pub fn published_date(&self) -> Option<&str> {
        self.published_at.as_deref().and_then(|s| s.get(..10))
    }
}

#[derive(serde::Deserialize)]
struct WireRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<WireAsset>,
}

#[derive(serde::Deserialize)]
struct WireAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Version {
    parts: [u64; 3],
    release: bool,
}

fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    if core.is_empty() {
        return None;
    }
    let mut parts = [0u64; 3];
    for (i, segment) in core.split('.').take(3).enumerate() {
        parts[i] = segment.parse().ok()?;
    }
    Some(Version {
        parts,
        release: core.len() == trimmed.len(),
    })
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Failed(String),
}

#[derive(Resource)]
pub struct UpdateCheck {
    pub status: UpdateStatus,
    /// A newly found version should open the Updates panel once.
    raise_pending: bool,
    skipped: Option<String>,
    pending: Option<Pending<Result<ReleaseInfo, String>>>,
    /// The app store that installed this app delivers its updates.
    pub store_managed: bool,
}

impl Default for UpdateCheck {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            raise_pending: false,
            skipped: load_skipped_version(),
            pending: None,
            store_managed: false,
        }
    }
}

impl UpdateCheck {
    pub fn available(&self) -> Option<&ReleaseInfo> {
        match &self.status {
            UpdateStatus::Available(release) => Some(release),
            _ => None,
        }
    }

    pub fn is_checking(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking)
    }

    pub fn start(&mut self) {
        if self.is_checking() {
            return;
        }
        self.pending = Some(Pending::spawn("updates", fetch_latest_release));
        self.status = UpdateStatus::Checking;
    }

    pub fn skip_available_version(&mut self) {
        if let Some(release) = self.available() {
            let version = release.version.clone();
            save_skipped_version(&version);
            self.skipped = Some(version);
        }
        self.raise_pending = false;
    }

    /// True once after a check finds a version the player hasn't skipped.
    pub fn take_raise_request(&mut self) -> bool {
        std::mem::take(&mut self.raise_pending)
    }
}

fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        // GitHub rejects API requests that arrive without a User-Agent.
        .user_agent(format!("XFChess/{CURRENT_VERSION}"))
        .build()
        .map_err(|e| format!("HTTP client: {e}"))?;

    let response = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .map_err(|e| format!("Could not reach GitHub ({e})"))?;

    let status = response.status();
    if !status.is_success() {
        // 403 here is almost always the 60-requests/hour unauthenticated rate
        // limit, which is shared per-IP.
        return Err(format!("GitHub returned {status}"));
    }

    let wire: WireRelease = response
        .json()
        .map_err(|e| format!("Unreadable release feed ({e})"))?;

    Ok(ReleaseInfo {
        version: wire
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string(),
        tag: wire.tag_name,
        page_url: if wire.html_url.is_empty() {
            RELEASES_URL.to_string()
        } else {
            wire.html_url
        },
        published_at: wire.published_at,
        assets: wire
            .assets
            .into_iter()
            .map(|a| ReleaseAsset {
                name: a.name,
                url: a.browser_download_url,
                size: a.size,
            })
            .collect(),
    })
}

pub fn open_in_browser(url: &str) {
    match webbrowser::open(url) {
        Ok(()) => info!("[UPDATE] Opened {url}"),
        Err(e) => warn!("[UPDATE] Could not open browser for {url}: {e}"),
    }
}

const SKIP_FILENAME: &str = "update_check.json";

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct SkipState {
    skipped_version: Option<String>,
}

fn skip_file_path() -> Option<PathBuf> {
    crate::platform::paths()
        .app_config
        .as_ref()
        .map(|dir| dir.join(SKIP_FILENAME))
}

fn load_skipped_version() -> Option<String> {
    let path = skip_file_path()?;
    let contents = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<SkipState>(&contents)
        .ok()?
        .skipped_version
}

fn save_skipped_version(version: &str) {
    let Some(path) = skip_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            warn!("[UPDATE] Could not create config dir: {e}");
            return;
        }
    }
    let state = SkipState {
        skipped_version: Some(version.to_string()),
    };
    match serde_json::to_string_pretty(&state) {
        Ok(json) => {
            if let Err(e) = std::fs::write(&path, json) {
                warn!("[UPDATE] Could not save skipped version: {e}");
            }
        }
        Err(e) => warn!("[UPDATE] Could not serialise skipped version: {e}"),
    }
}

#[cfg(not(target_os = "android"))]
fn start_update_check(mut check: ResMut<UpdateCheck>) {
    info!("[UPDATE] Running {CURRENT_VERSION}; checking for a newer release");
    check.start();
}

/// Whether the app store that installed this app keeps it updated, so the game should
/// not offer downloads itself. `installer` is Android's installing package name.
pub fn store_manages_updates(installer: Option<&str>) -> bool {
    installer.is_some_and(|name| {
        // The Solana dApp Store, and Google Play should the app ever be listed there.
        name.contains("solanamobile") || name == "com.android.vending"
    })
}

/// A store install updates through the store; an APK installed by hand only learns
/// about new versions from this check.
#[cfg(target_os = "android")]
fn start_update_check(mut check: ResMut<UpdateCheck>) {
    let installer = crate::platform::android::installer_package();
    if store_manages_updates(installer.as_deref()) {
        info!("[UPDATE] Installed by {installer:?}; the store handles updates");
        check.store_managed = true;
        return;
    }
    info!("[UPDATE] Running {CURRENT_VERSION} (installer {installer:?}); checking for a newer APK");
    check.start();
}

fn poll_update_check(mut check: ResMut<UpdateCheck>) {
    let Some(pending) = check.pending.as_ref() else {
        return;
    };
    let result = match pending.poll() {
        Poll::Running => return,
        Poll::Ready(result) => result,
        Poll::Lost => Err("Update check stopped unexpectedly".to_string()),
    };
    check.pending = None;

    match result {
        Ok(release) if is_newer(&release.version, CURRENT_VERSION) => {
            info!(
                "[UPDATE] {} is available (running {CURRENT_VERSION})",
                release.version
            );
            // Raise the panel once per version; a skipped version stays quiet
            // until the player opens the panel from the menu themselves.
            check.raise_pending = check.skipped.as_deref() != Some(release.version.as_str());
            check.status = UpdateStatus::Available(release);
        }
        Ok(release) => {
            info!(
                "[UPDATE] Up to date ({CURRENT_VERSION}; latest release is {})",
                release.version
            );
            check.status = UpdateStatus::UpToDate;
        }
        Err(e) => {
            warn!("[UPDATE] Check failed: {e}");
            check.status = UpdateStatus::Failed(e);
        }
    }
}

/// The minimum version the backend asks of this platform for wagered play, set when this
/// build is older. Store reviews hold back phone releases, so an installed app can lag a
/// backend change; it keeps casual and offline play and is told to update.
static WAGERED_UPDATE_REQUIRED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// `Some(minimum)` when this build is too old for wagered play.
pub fn wagered_update_required() -> Option<&'static str> {
    WAGERED_UPDATE_REQUIRED.get().map(String::as_str)
}

/// The platform's minimum when `current` is below it.
pub fn required_update(
    min_versions: &std::collections::BTreeMap<String, String>,
    platform: Platform,
    current: &str,
) -> Option<String> {
    let minimum = min_versions.get(platform.id())?;
    is_newer(minimum, current).then(|| minimum.clone())
}

const POLICY_RETRIES: u32 = 3;
const POLICY_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

/// Tags backend requests with this build's version and platform, then asks the backend
/// whether the build is still new enough for wagered play.
fn start_client_policy_check() {
    let Some(platform) = Platform::current() else {
        return;
    };
    xfchess_client_network::backend::set_client_identity(CURRENT_VERSION, platform.id());
    crate::core::net_task::spawn_detached("client-policy", move || {
        let mut answer = xfchess_client_network::backend::fetch_client_policy();
        // A phone may start with no signal yet, or be slow on its first secure connection.
        for _ in 0..POLICY_RETRIES {
            let Err(error) = &answer else {
                break;
            };
            info!("[UPDATE] Client policy check will be retried: {error}");
            std::thread::sleep(POLICY_RETRY_DELAY);
            answer = xfchess_client_network::backend::fetch_client_policy();
        }
        match answer {
            Ok(min_versions) => {
                // scripts/ci/android_menu_smoke.sh waits for this line.
                info!("[UPDATE] Reached the server");
                if let Some(minimum) = required_update(&min_versions, platform, CURRENT_VERSION) {
                    warn!("[UPDATE] Wagered play needs {minimum} or newer (running {CURRENT_VERSION})");
                    let _ = WAGERED_UPDATE_REQUIRED.set(minimum);
                }
            }
            // An unreachable backend blocks wagered play anyway; do not guess.
            Err(e) => warn!("[UPDATE] Client policy check failed: {e}"),
        }
    });
}

pub struct UpdateCheckPlugin;

impl Plugin for UpdateCheckPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<UpdateCheck>()
            .add_systems(Update, poll_update_check)
            .add_systems(Startup, (start_update_check, start_client_policy_check));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wagered_play_needs_the_platform_minimum() {
        let min_versions: std::collections::BTreeMap<String, String> =
            [("android".to_string(), "0.2.0".to_string())].into();
        assert_eq!(
            required_update(&min_versions, Platform::Android, "0.1.9").as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            required_update(&min_versions, Platform::Android, "0.2.0"),
            None
        );
        assert_eq!(
            required_update(&min_versions, Platform::Windows, "0.0.1"),
            None
        );
    }

    #[test]
    fn newer_versions_are_detected() {
        assert!(is_newer("0.0.2", "0.0.1"));
        assert!(is_newer("0.1.0", "0.0.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(is_newer("0.2.10", "0.2.9"));
    }

    #[test]
    fn same_or_older_versions_are_not_offered() {
        assert!(!is_newer("0.0.1", "0.0.1"));
        assert!(!is_newer("0.0.1", "0.0.2"));
        // A dev build ahead of the newest release must not be told to
        // "update" backwards.
        assert!(!is_newer("0.0.1", "0.1.0"));
    }

    #[test]
    fn tags_may_carry_a_v_prefix() {
        assert!(is_newer("v0.0.2", "0.0.1"));
        assert!(!is_newer("v0.0.1", "v0.0.1"));
    }

    #[test]
    fn prereleases_sort_below_their_release() {
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(is_newer("1.0.0-rc.1", "0.9.0"));
    }

    #[test]
    fn unparseable_versions_never_nag() {
        assert!(!is_newer("nightly", "0.0.1"));
        assert!(!is_newer("0.0.2", "unknown"));
        assert!(!is_newer("", "0.0.1"));
    }

    #[test]
    fn assets_match_the_release_workflow_filenames() {
        let release = ReleaseInfo {
            version: "0.0.1".into(),
            tag: "v0.0.1".into(),
            page_url: "https://github.com/trilltino/XFChess/releases/tag/v0.0.1".into(),
            published_at: Some("2026-08-16T21:28:24Z".into()),
            assets: vec![
                asset("XFChess-0.0.1.dmg"),
                asset("XFChess-linux-x86_64-0.0.1.tar.gz"),
                asset("XFChess-chromeos-x86_64-0.0.1.tar.gz"),
                asset("XFChess-Setup-0.0.1.exe"),
                asset("XFChess-android-arm64-0.0.1.apk"),
            ],
        };

        let name = |p: Platform| release.asset_for(p).map(|a| a.name.as_str());
        assert_eq!(
            name(Platform::Android),
            Some("XFChess-android-arm64-0.0.1.apk")
        );
        assert_eq!(name(Platform::Windows), Some("XFChess-Setup-0.0.1.exe"));
        assert_eq!(name(Platform::MacOs), Some("XFChess-0.0.1.dmg"));
        assert_eq!(
            name(Platform::Linux),
            Some("XFChess-linux-x86_64-0.0.1.tar.gz")
        );
        assert_eq!(
            name(Platform::ChromeOs),
            Some("XFChess-chromeos-x86_64-0.0.1.tar.gz")
        );
    }

    #[test]
    fn only_store_installs_skip_the_update_check() {
        assert!(store_manages_updates(Some("com.solanamobile.dappstore")));
        assert!(store_manages_updates(Some("com.android.vending")));
        // Installed by hand: through the package installer, a browser or adb.
        assert!(!store_manages_updates(Some(
            "com.google.android.packageinstaller"
        )));
        assert!(!store_manages_updates(Some("com.android.chrome")));
        assert!(!store_manages_updates(None));
    }

    #[test]
    fn a_missing_asset_falls_back_to_the_release_page() {
        // v0.0.1 shipped without a Chrome OS asset.
        let release = ReleaseInfo {
            version: "0.0.1".into(),
            tag: "v0.0.1".into(),
            page_url: "https://github.com/trilltino/XFChess/releases/tag/v0.0.1".into(),
            published_at: None,
            assets: vec![asset("XFChess-Setup-0.0.1.exe")],
        };
        assert_eq!(release.asset_for(Platform::ChromeOs), None);
        assert_eq!(
            release.download_url_for(Platform::ChromeOs),
            "https://github.com/trilltino/XFChess/releases/tag/v0.0.1"
        );
    }

    #[test]
    fn published_date_is_the_calendar_day() {
        let release = ReleaseInfo {
            version: "0.0.1".into(),
            tag: "v0.0.1".into(),
            page_url: RELEASES_URL.into(),
            published_at: Some("2026-08-16T21:28:24Z".into()),
            assets: vec![],
        };
        assert_eq!(release.published_date(), Some("2026-08-16"));
    }

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            url: format!("https://example.invalid/{name}"),
            size: 150 * 1_048_576,
        }
    }
}
