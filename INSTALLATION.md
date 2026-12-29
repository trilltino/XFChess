# Installing XFChess

Get the latest release here; `<version>` below stands for its number:
<https://github.com/trilltino/XFChess/releases/latest>

| Platform | Download | Status |
|---|---|---|
| Windows 10/11 (64-bit) | `XFChess-Setup-<version>.exe` | Available |
| macOS 10.15+ (Intel and Apple Silicon) | `XFChess-<version>.dmg` | Available |
| Linux (x86_64) | `XFChess-linux-x86_64-<version>.tar.gz` | Available |
| Chrome OS (x86_64, Linux enabled) | `XFChess-chromeos-x86_64-<version>.tar.gz` | Available |
| Android 12+ (arm64) | `XFChess-android-arm64-<version>.apk` | Testing, see [Android](#android) |

The game ships with its Stockfish engine bundled. You do not need to install a chess engine.

The builds are **unsigned** at this stage, so Windows and macOS will warn you the first time you open them. The steps below say what to click.

## What you need for online and wagered games

Offline play and playing the AI work without any account. Online play needs an internet connection. Wagered games also need a Solana wallet:

- The **Phantom** or **Solflare** extension installed in your default browser. The game opens wallet approvals there. On Windows, if your default browser is Chrome, Edge or another Chromium browser, they open in a small window of their own.
- Some test USDC for staked games while the beta runs on devnet. Get it from <https://faucet.circle.com> (choose Solana Devnet). Free games need none.

---

## Windows

1. Download `XFChess-Setup-<version>.exe` from the release page.
2. Run it. If Windows SmartScreen shows "Windows protected your PC", click **More info**, then **Run anyway**.
3. Accept the administrator prompt. The installer puts the game in `C:\Program Files\XFChess`.
4. Leave **Launch XFChess** ticked on the last page, or start it later from the Start menu or the desktop shortcut.

The Start menu also has **XFChess (2nd Instance)**. Use it to run two copies on one PC, for example to test an online game against yourself.

**Uninstall:** Settings > Apps > Installed apps > XFChess > Uninstall.

**Troubleshooting**
- *The window does not appear:* the installer stops any running copy first. If you still see nothing, end `xfchess.exe` and `xfchess-tauri.exe` in Task Manager and start the game again.
- *Wallet approvals do not open:* install Chrome or Edge, then the Phantom or Solflare extension, and sign in to it once.

---

## macOS

1. Download `XFChess-<version>.dmg`.
2. Open it and drag **XFChess** onto the **Applications** shortcut.
3. The first launch is blocked because the app is not notarized by Apple. Either:
   - Right-click (or Control-click) **XFChess** in Applications, choose **Open**, then **Open** again; or
   - Open **System Settings > Privacy & Security**, scroll down, and click **Open Anyway** next to the XFChess message.

   If macOS says the app is damaged, run this once in Terminal and try again:
   ```sh
   xattr -dr com.apple.quarantine /Applications/XFChess.app
   ```
4. Later launches work normally.

**Apple Silicon (M1 and newer):** the build is Intel (x86_64) and runs through Rosetta 2. If macOS offers to install Rosetta, accept. To install it ahead of time:
```sh
softwareupdate --install-rosetta --agree-to-license
```

**Uninstall:** drag XFChess from Applications to the Trash.

---

## Linux

Tested for x86_64 with a desktop session (X11 or Wayland) and working graphics drivers (OpenGL or Vulkan).

1. Install the runtime libraries. On Debian or Ubuntu:
   ```sh
   sudo apt-get update
   sudo apt-get install -y libasound2 libudev1 libxkbcommon-x11-0 \
     libgl1 libvulkan1 mesa-vulkan-drivers \
     libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3
   ```
   On Fedora: `sudo dnf install alsa-lib systemd-libs libxkbcommon-x11 mesa-libGL mesa-vulkan-drivers webkit2gtk4.1 libayatana-appindicator-gtk3 xdotool`. Package names differ by distro; the libraries listed are what the game and its wallet helper link against.
2. Download and unpack the tarball:
   ```sh
   tar -xzf XFChess-linux-x86_64-<version>.tar.gz
   cd linux
   ./launch.sh
   ```
   `launch.sh` starts the wallet helper (`xfchess-tauri`) and then the game (`xfchess`). Keep all the files in that folder together. The game finds its `assets/`, `wallet-ui/` and `stockfish` next to the executables.
3. If a file is not executable after unpacking: `chmod +x launch.sh xfchess xfchess-tauri stockfish`.

**Uninstall:** delete the unpacked folder.

---

## Chrome OS

The Chrome OS download is the same Linux build, run inside Chrome OS's Linux environment (Crostini). It needs a Chromebook with **x86_64** and Linux support. ARM Chromebooks are not supported by this build.

1. Turn on Linux: **Settings > Advanced > Developers > Linux development environment > Turn on**.
2. Download `XFChess-chromeos-x86_64-<version>.tar.gz`. Move it into **Linux files** with the Files app.
3. In the Linux terminal, follow the [Linux](#linux) steps. The Debian packages in step 1 apply, because Crostini is Debian.
4. If the window does not appear or rendering is slow, your Chromebook's GPU support for Linux apps may be limited. Check **Settings > Advanced > Developers** for GPU or Vulkan options, and make sure Chrome OS is up to date.

For wallet approvals, install Phantom or Solflare in the Chrome OS browser, not in the Linux container.

---

## Android

Android builds are in testing. Each release attaches a signed `XFChess-android-arm64-<version>.apk`, and the Solana dApp Store listing on Seeker phones follows once the store approves it. Store installs update through the store; a hand-installed APK tells you in the game's Updates panel when a newer one is out.

To install the APK by hand, open it on the phone and allow your browser or file manager to install apps when Android asks. Phones need Android 12 or newer and a 64-bit ARM processor.

### Wallets on Android

Wagered games need a Solana wallet. Under **Play Online > Solana Multiplayer > Connect Wallet** you can pick:

- **Wallet app.** Phantom, Solflare, or the Seed Vault wallet built into Seeker phones, through Solana's Mobile Wallet Adapter. Install the wallet app first. The game is on devnet, so switch the wallet to devnet (Phantom calls this Testnet Mode, in its developer settings).
- **Continue with Google.** Signs you in with Privy and creates a wallet for you, with no wallet app needed. It appears in builds made with a Privy app client id.

The first sign-in asks you to approve one message, then to set up your profile (handle, country, date of birth) with one transaction.

### Building the Android app

You need:

| Tool | Version |
|---|---|
| Rust (stable) with the Android targets | `rustup target add aarch64-linux-android x86_64-linux-android` |
| JDK | 17 or newer |
| Android SDK | platform 35, build-tools |
| Android NDK | `27.2.12479018` |
| `cargo-ndk` | `cargo install cargo-ndk --version 4.1.2 --locked` |
| `just` | `cargo install just` |

```sh
sdkmanager --install "ndk;27.2.12479018" "platforms;android-36"
```

From the repo root on Windows:

| Command | What it does |
|---|---|
| `just android-check` | Type-checks the game for phones and the emulator, without building |
| `just android-phone` | Builds a debug APK, installs it on a USB-connected phone and starts it |
| `just android-emulator-setup` | Installs the Android emulator and an Android 15 image, and creates the `xfchess` virtual phone |
| `just android-emulator` | Starts the virtual phone with your graphics card's acceleration |
| `just android-emu` | Builds an x86_64 debug APK, installs it on the running emulator and starts it |
| `just android-mock-wallet` | Installs Solana Mobile's test wallet on the emulator, for wallet testing without Phantom |
| `just android-log` | Follows the game's log from the phone or emulator |
| `just build-android` | Builds the release APK; it is signed only when the `XFCHESS_KEYSTORE_*` variables are set |

On a phone, enable **Developer options > USB debugging** first. The emulator needs Windows Hypervisor Platform turned on (Windows Features). Its build has no computer opponent, because Stockfish publishes Android builds for ARM phones only.

---

## Building from source (all desktop platforms)

You only need this if you want to change the code.

```sh
git clone https://github.com/trilltino/XFChess.git
cd XFChess
cargo install just
(cd apps/tauri/wallet-ui && npm ci && npm run build)
cargo build --release --bin xfchess --features solana
cargo build --release -p xfchess-tauri
```
Needs Rust stable, Node.js 20, and a C toolchain. On Windows, building the Anchor program also needs a prebuilt Win64 OpenSSL and `OPENSSL_NO_VENDOR=1`. Run `just` to list the other commands.

---

## Verifying a download

Each release lists the file sizes on its page. To compare what you downloaded:
```sh
gh release view --repo trilltino/XFChess --json assets --jq '.assets[] | "\(.name) \(.size)"'
```
Only download from the official repository above.
