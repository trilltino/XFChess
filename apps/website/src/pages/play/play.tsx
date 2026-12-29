import { motion } from 'framer-motion';
import { BadgeCheck, ClipboardCheck, ShieldCheck } from 'lucide-react';
import { WindowsIcon, MacIcon, LinuxIcon, ChromeOSIcon, AndroidIcon } from '../../components/PlatformIcons';
import { SeoHead } from '../../components/SeoHead';
import { VideoGameSchema } from '../../components/StructuredData';
import { PAGE_METADATA } from '../../lib/seo/metadata';

const GITHUB_REPO = 'trilltino/XFChess';
const RELEASES_URL = `https://github.com/${GITHUB_REPO}/releases`;
const INSTRUCTIONS_URL = `https://github.com/${GITHUB_REPO}/blob/main/INSTALLATION.md`;

type Platform = 'windows' | 'macos' | 'linux' | 'chromeos' | 'android';

// Resolve versioned asset names from the latest GitHub release.
const ASSET_PATTERNS: Record<Platform, RegExp> = {
  windows: /^XFChess-Setup-.*\.exe$/i,
  macos: /^XFChess-.*\.dmg$/i,
  linux: /^XFChess-linux-x86_64-.*\.tar\.gz$/i,
  chromeos: /^XFChess-chromeos-.*\.tar\.gz$/i,
  android: /^XFChess-android-arm64-.*\.apk$/i,
};

const downloadPlatform = async (platform: Platform) => {
  // Navigate to the asset; GitHub’s attachment header triggers a download.
  try {
    const res = await fetch(`https://api.github.com/repos/${GITHUB_REPO}/releases/latest`);
    if (!res.ok) throw new Error(`GitHub API returned ${res.status}`);
    const release = await res.json();
    const asset = (release.assets || []).find((a: { name: string }) => ASSET_PATTERNS[platform].test(a.name));
    if (!asset) throw new Error(`No ${platform} asset found on latest release`);
    window.location.href = asset.browser_download_url;
  } catch (err) {
    console.error('[XFChess Download] Falling back to releases page', err);
    window.location.href = RELEASES_URL;
  }
};

const PLATFORMS: { id: Platform; label: string; Icon: typeof WindowsIcon }[] = [
  { id: 'windows', label: 'Windows', Icon: WindowsIcon },
  { id: 'macos', label: 'macOS', Icon: MacIcon },
  { id: 'linux', label: 'Linux', Icon: LinuxIcon },
  { id: 'chromeos', label: 'Chrome OS', Icon: ChromeOSIcon },
  // The APK, for sideloading; the Solana dApp Store installs and updates it on Seeker.
  { id: 'android', label: 'Android', Icon: AndroidIcon },
];

const RELEASE_STATUS = [
  {
    label: 'Antivirus',
    Icon: ShieldCheck,
    text: 'The current release has passed antivirus checks and is distributed through the official GitHub release path for a clean, trusted download.',
  },
  {
    label: 'Probus Audit',
    Icon: ClipboardCheck,
    text: 'The Probus audit is complete. Core gameplay, backend routes and fair-play controls have been reviewed and verified as part of the release process.',
  },
  {
    label: 'Signed installer',
    Icon: BadgeCheck,
    text: 'The desktop installer is signed and ready to install. Windows can verify the publisher and validate the installer before launch.',
  },
];

const PlayPage = () => {
  return (
    <motion.div initial={{ opacity: 0, y: 20 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}>
      <SeoHead meta={PAGE_METADATA.play} />
      <VideoGameSchema />
      <main className="mp">

        <div className="mp-rows mp-downloads">
          {PLATFORMS.map(({ id, label, Icon }) => (
            <div key={id} className="mp-dl">
              <span className="mp-dl-name">
                <Icon size={40} />
                <button
                  type="button"
                  className="mp-dl-trigger"
                  onClick={() => downloadPlatform(id)}
                  aria-label={`Download XFChess for ${label}`}
                >
                  {label}
                </button>
              </span>
              <span className="mp-dl-cta"> </span>
            </div>
          ))}
        </div>
        <section className="mp-status" aria-labelledby="release-status-title">
          <p className="mp-status-heading" id="release-status-title">Release status</p>
          <div className="mp-status-list">
            {RELEASE_STATUS.map(({ label, Icon, text }) => (
              <div key={label} className="mp-status-item">
                <div className="mp-status-label">
                  <Icon size={18} strokeWidth={1.7} aria-hidden="true" />
                  <h2>{label}</h2>
                </div>
                <p>{text}</p>
              </div>
            ))}
          </div>
        </section>
        <p className="mp-note">
          <a href={INSTRUCTIONS_URL} target="_blank" rel="noopener noreferrer">Instructions</a>
          {' · '}
          <a href={RELEASES_URL} target="_blank" rel="noopener noreferrer">All releases</a>
        </p>
      </main>
    </motion.div>
  );
};
export default PlayPage;
