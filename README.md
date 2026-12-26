```text
              .     *     .
          \     \   |   /     /         ███████╗ ██████╗ ██╗     ██╗   ██╗███████╗
        .   \  .-'‾‾‾‾‾'-.  /   .       ██╔════╝██╔═══██╗██║     ██║   ██║██╔════╝
     ───────  /   ╭───╮   \  ───────    ███████╗██║   ██║██║     ██║   ██║███████╗
              │   │ ✦ │   │             ╚════██║██║   ██║██║     ██║   ██║╚════██║
     ───────  \   ╰───╯   /  ───────    ███████║╚██████╔╝███████╗╚██████╔╝███████║
        '   /  '-._____.-'  \   '       ╚══════╝ ╚═════╝ ╚══════╝ ╚═════╝ ╚══════╝
          /     /   |   \     \         ───────────────────────────────────────────
              '     *     '             Fast, Ad-Free Terminal Anime Theatre · v3.0
```

**Solus** is a fast, lightweight anime theatre and AniList / MyAnimeList companion that runs right inside your terminal—with crisp cover art, sharper Anime4K video quality, verified always-in-sync subtitles, automatic intro & outro skipping, Sprout & Savage modes, and a fraction of the memory a web browser uses.

---

## Demo

https://github.com/user-attachments/assets/a7c6c35f-ac28-49ef-bb0f-fbfc72bc4177

---

## Solus vs. Anime Sites in a Web Browser

| Feature | Anime Sites in a Browser | Solus v3.0 |
| :--- | :--- | :--- |
| **Memory (RAM) Usage** | Heavy (~900 MB – 2.5 GB+ per session) | Featherweight (~17 MB on launch) |
| **App Size** | Full browser engine (500 MB – 1 GB+) | Tiny single app (~15 MB) |
| **Browsing Speed** | Slow page reloads & heavy scripts | Instant startup & snappy scrolling |
| **Video Quality** | Compressed, soft browser playback | Crisp `mpv` playback + real-time **Anime4K** upscaling |
| **Ads & Popups** | Aggressive pop-unders, redirects & trackers | Zero ads, zero popups, zero tracking |
| **Subtitles** | Out-of-sync or broken fan tracks | Verified, pre-synced languages—only working tracks appear |
| **Intros, Outros & Fillers** | Manual scrubbing & surprise filler episodes | Automatic **AniSkip** OP/ED skip + Filler episode badges |
| **Interface Modes** | Cluttered sidebars & noisy banners | **Sprout Mode** (chill & clean) or **Savage Mode** (full pro deck) |
| **Offline Watching** | No built-in downloader | Fast **2-Step Offline Downloader** with live dual progress bars |
| **Multilingual Display** | Broken Arabic & cramped international text | Proper right-to-left **Arabic** & clean global language support |
| **Clutter & Distractions** | Banners, comment spam & heavy chrome | Pure-Ink transparent design—just your anime and crisp artwork |

---

## What You Get

- **Two Ways to Watch (Sprout & Savage Modes):** Pick your vibe every time Solus opens—**Sprout Mode** gives you an airy poster gallery and simple menus for relaxed watching, while **Savage Mode** opens the full command deck with every pro playback control right in front of you. Switch anytime in Settings (`s`).
- **Pure-Ink Design & Instant Cover Art:** Clean glowing frames, bold colored text, and transparent popups with zero heavy sticker clutter. Posters load automatically across your entire screen the moment they appear, and you can customize your **Poster Size** and **Home Rows** right in Settings.
- **Verified, Always-In-Sync Subtitles:** Before listing any subtitle language on an episode, Solus checks that it actually works, matches the real language, and lines up cleanly with the episode's voices—no broken tracks, no wrong-episode mix-ups, and no manual fiddling.
- **Sharper, Cinema-Grade Playback:** Watch anime in a dedicated `mpv` window with real-time **Anime4K** upscaling, smooth seeking with zero audio lag, automatic **AniSkip** intro/outro skipping, floating **Picture-in-Picture** windows, and clean fullscreen handoff.
- **Upgraded Live Anime Search (`/`):** Explore trending and seasonal anime even before typing a letter. Filter by **Format** (TV/Movie/OVA), **Airing Status**, **Season**, **Sort**, or **Genre** chips, and flip between a visual **Poster Grid** and **Split Preview**.
- **Click-Everything Mouse + Keyboard Freedom:** Click anime posters, calendar days, inline Settings dropdowns, episode tiles, and the top-right **Help `[?]`** shortcut guide—or fly effortlessly with full keyboard shortcuts.
- **Fast, Clean 2-Step Offline Downloader (`Shift+D`):** Download single episodes, ranges, or all unwatched episodes at full speed in **MP4** or **MKV** with built-in or burned-in, locally audio-synced subtitles in the language you choose. Track both **Stream Download** and **Processing** live on two progress bars while your movie folder stays spotless with only your finished episode.
- **Handy Extras Built In:** Live **AniList + MyAnimeList** two-way syncing, **Built-In SOCKS5/HTTP Proxy & Tunnel**, **In-Player Quality & Upscaling Menu**, **Native KDE Konsole HD Graphics**, **Linux MPRIS OS Media Controls**, **3-Tier Hyprland/Wayland Crash Recovery**, **One-Click Privacy-Safe Bug Reports**, **Tailored** recommendations, **Watch Queue & Playlists**, **7-Day Release Calendar**, **Taste Analytics**, **Mobile Phone QR Remote**, **Smart TV Casting**, multiple local profiles, and SHA256-verified hands-free updates.

---

## Installation & Updates

Follow the step-by-step instructions for your operating system below so every dependency and shell `PATH` is configured cleanly on the first try.

---

### macOS (Apple Silicon & Intel)

> **Why a terminal matters:** The built-in macOS Terminal makes anime posters and episode artwork look blurry or pixelated. Installing **Ghostty** or **Kitty** gives you razor-sharp HD artwork, smooth scrolling, and clean transparent backgrounds.

#### Step 1 — Install Homebrew *(Required on macOS)*
A fresh or factory-reset Mac does not come with Homebrew pre-installed. Open the built-in **Terminal** app and run:
```bash
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
```
*(Enter your Mac login password when prompted. If macOS asks to install Apple's Xcode Command Line Tools, allow it to finish.)*

#### Step 2 — Add Homebrew to your `zsh` PATH *(Required on Apple Silicon M1–M4)*
Right after Homebrew finishes installing, add it to your default `zsh` shell so `brew`, `solus`, and `mpv` are always recognized:
```bash
echo 'eval "$(/opt/homebrew/bin/brew shellenv)"' >> ~/.zshrc
eval "$(/opt/homebrew/bin/brew shellenv)"
```
*(Intel Macs install Homebrew to `/usr/local/bin`, which is usually already in `PATH`. Run `brew --version` to verify Homebrew works before continuing.)*

#### Step 3 — Install Solus & a Recommended Terminal
Pick **one** option below. The installer automatically installs `mpv`, `ffmpeg`, `yt-dlp`, the optional `ani-cli` helper (from GitHub), your chosen terminal, and `solus`:

**Option A — Install with Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal ghostty
```

**Option B — Install with Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal kitty
```

**Update Solus *(Already Have a Terminal)*:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --no-terminal
```

#### Step 4 — Launch Solus
Open **Ghostty** or **Kitty** (from Applications / Spotlight) and run:
```bash
solus
```
*(If your current terminal says `solus: command not found`, open a new terminal window or run `source ~/.zshrc`.)*

---

### Linux (Ubuntu / Debian, Arch, Fedora, openSUSE)

> **Why a terminal matters:** Standard system terminals cannot render crisp HD anime posters. Installing **Ghostty** or **Kitty** unlocks sharp cover art, episode thumbnails, and clean transparency.

#### Step 1 — Make Sure `curl` & `sudo` Are Available
Most Linux distros include both by default. On a minimal Ubuntu/Debian install, run:
```bash
sudo apt update && sudo apt install -y curl git
```
*(The Solus installer automatically detects `apt`, `pacman`, `dnf`, or `zypper` and installs `mpv`, `ffmpeg`, `yt-dlp`, `fzf`, `git`, and `ani-cli` for you.)*

#### Step 2 — Install Solus & a Recommended Terminal
Pick **one** option below (you will be prompted for your `sudo` password to install system media packages):

**Option A — Install with Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal ghostty
```
*(Note: Ghostty is in Arch's official repos; on Ubuntu/Debian/Fedora where Ghostty isn't in default repos, Solus will still install and link you to [ghostty.org](https://ghostty.org/docs/install/binary), or choose Kitty below for a one-command install.)*

**Option B — Install with Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal kitty
```

**Update Solus *(Already Have a Terminal)*:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --no-terminal
```

#### Step 3 — Reload PATH & Launch Solus
Solus installs to `/usr/local/bin` or `~/.local/bin` and automatically updates your shell config (`~/.bashrc`, `~/.zshrc`, or `config.fish`). Open **Ghostty** or **Kitty** (a fresh terminal session automatically picks up the updated `PATH`) and run:
```bash
solus
```
*(If you stay in the same terminal window and see `solus: command not found`, run `export PATH="$HOME/.local/bin:$PATH"` or `source ~/.bashrc` / `source ~/.zshrc`.)*

---

### Windows 10 / 11 (PowerShell)

> **Why a terminal matters:** The classic Windows Command Prompt (`cmd.exe`) cannot display sharp anime cover art or episode thumbnails. Pick any of these three modern Windows terminals:
> - **WezTerm** — Fast, GPU-powered, sharp artwork and rich customization.
> - **Rio** — Ultra-fast modern terminal with crisp artwork (the closest Windows sibling to Ghostty/Kitty).
> - **Windows Terminal** — Microsoft's modern terminal with built-in image support and zero setup friction.

#### Step 1 — Open PowerShell *(Standard User — Do NOT Run as Administrator)*
Press **`Win + X`** and choose **Terminal** or **Windows PowerShell** (standard user mode, **not** Administrator — the Scoop package manager installs to your user folder and blocks Admin shells by default).

If Windows displays a script execution policy error on a fresh PC, allow user scripts once:
```powershell
Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser
```

#### Step 2 — Install Solus & a Recommended Terminal
Pick **one** option below. The installer automatically installs **Scoop**, `git`, `mpv`, `ffmpeg`, `yt-dlp`, `ani-cli`, your chosen terminal, and `solus.exe` (and adds Solus to your User `PATH`):

**Option A — Install with WezTerm:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal wezterm
```

**Option B — Install with Rio:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal rio
```

**Option C — Install with Windows Terminal:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal wt
```

**Update Solus *(Already Have a Terminal)*:**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -NoTerminal
```

#### Step 3 — Launch Solus
Close the old PowerShell window so Windows loads your updated `PATH`, open **WezTerm**, **Rio**, or **Windows Terminal**, and run:
```powershell
solus
```

---

### Raspberry Pi / Linux ARM64
Dedicated low-RAM 64-bit ARM setup scripts are available in [docs/raspberry-pi.md](docs/raspberry-pi.md).

---

### Getting Started & Quick Troubleshooting
Open your installed terminal (**Ghostty**, **Kitty**, **WezTerm**, **Rio**, or **Windows Terminal**) and run:

```bash
solus
```

Handy CLI commands:
```bash
solus --version          # Show Solus version
solus doctor             # Check mpv, ffmpeg, yt-dlp, GPU/Wayland, Konsole & install channel
solus update             # Check, verify SHA256, and update Solus from the terminal
solus report             # Export a privacy-scrubbed bug report to ~/Solus/Bug Reports/
solus logs --tail 120    # View recent scrubbed session & mpv logs (--debug for verbose)
solus remote --port 8485 # Launch standalone phone remote server
solus --profile Alice    # Open directly into a local profile
```

Press **`?`** (or click **`Help [?]`**) anytime inside Solus to view the interactive shortcut guide.

- **`solus: command not found` right after installing?** Close and reopen your terminal (macOS/Linux: `source ~/.zshrc` or `source ~/.bashrc`) so your shell reloads `PATH`.
- **Missing video player or blurry covers?** Run `solus doctor` (or press `!` inside Solus) to verify `mpv`, `ffmpeg`, `yt-dlp`, and terminal graphics support.

---

## License
Open source under the [MIT License](LICENSE).
