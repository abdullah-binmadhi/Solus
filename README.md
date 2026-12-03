```text
              .     *     .
          \     \   |   /     /         ███████╗ ██████╗ ██╗     ██╗   ██╗███████╗
        .   \  .-'‾‾‾‾‾'-.  /   .       ██╔════╝██╔═══██╗██║     ██║   ██║██╔════╝
     ───────  /   ╭───╮   \  ───────    ███████╗██║   ██║██║     ██║   ██║███████╗
              │   │ ✦ │   │             ╚════██║██║   ██║██║     ██║   ██║╚════██║
     ───────  \   ╰───╯   /  ───────    ███████║╚██████╔╝███████╗╚██████╔╝███████║
        '   /  '-._____.-'  \   '       ╚══════╝ ╚═════╝ ╚══════╝ ╚═════╝ ╚══════╝
          /     /   |   \     \         ───────────────────────────────────────────
              '     *     '             Fast, Ad-Free Terminal Anime Theatre · v2.0
```

**Solus** is a fast, lightweight anime theatre and AniList / MyAnimeList companion that runs right inside your terminal—with crisp cover art, sharper Anime4K video quality, verified always-in-sync subtitles, automatic intro & outro skipping, Sprout & Savage modes, and a fraction of the memory a web browser uses.

---

## Demo

https://github.com/user-attachments/assets/a7c6c35f-ac28-49ef-bb0f-fbfc72bc4177

---

## Solus vs. Anime Sites in a Web Browser

| Feature | Anime Sites in a Browser | Solus v2.0 |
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
- **Fast, Clean 2-Step Offline Downloader (`Shift+D`):** Download single episodes, ranges, or all unwatched episodes at full speed in **MP4** or **MKV** with built-in or burned-in English subtitles. Track both **Stream Download** and **Processing** live on two progress bars while your movie folder stays spotless with only your finished episode.
- **Handy Extras Built In:** Live **AniList + MyAnimeList** two-way syncing, **Tailored** recommendations, **Watch Queue & Playlists**, **7-Day Release Calendar**, **Taste Analytics**, **Mobile Phone QR Remote**, **Smart TV Casting**, multiple local profiles, and 1-click self-updates.

---

## Installation & Updates

### macOS & Linux

#### First-Time Install — Pick a Terminal *(Important)*
> **Why this matters:** Standard built-in terminals make anime posters and episode artwork look blurry or pixelated. Installing **Ghostty** or **Kitty** gives you razor-sharp artwork, smooth scrolling, and clean transparent backgrounds.

Each command below installs your chosen terminal along with Solus and its media player tools (`mpv`, `ffmpeg`, `yt-dlp`, `ani-cli`) automatically.

**Option A — Install with Ghostty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal ghostty
```

**Option B — Install with Kitty:**
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal kitty
```

#### Update Solus *(Already Have a Terminal)*
Installs or updates Solus and its media tools without reinstalling a terminal:
```bash
curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --no-terminal
```

---

### Windows 10 / 11 (PowerShell)

#### First-Time Install — Pick a Terminal *(Important)*
> **Why this matters:** The classic Windows Command Prompt cannot display sharp anime cover art or episode thumbnails. Pick any of these three modern Windows terminals for crisp artwork and smooth performance:
> - **WezTerm** — Fast, GPU-powered, sharp artwork and rich customization.
> - **Rio** — Ultra-fast modern terminal with crisp artwork (the closest Windows sibling to Ghostty/Kitty).
> - **Windows Terminal** — Microsoft's modern terminal with built-in image support and zero setup friction.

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

#### Update Solus *(Already Have a Terminal)*
Installs or updates Solus and its media tools without touching your terminal:
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -NoTerminal
```

---

### Raspberry Pi / Linux ARM64
Dedicated low-RAM 64-bit ARM setup scripts are available in [docs/raspberry-pi.md](docs/raspberry-pi.md).

---

### Getting Started
Open your installed terminal (**Ghostty**, **Kitty**, **WezTerm**, **Rio**, or **Windows Terminal**) and run:

```bash
solus
```

Handy CLI commands:
```bash
solus --version          # Show Solus version
solus doctor             # Check mpv, ffmpeg & graphics setup
solus remote --port 8485 # Launch standalone phone remote server
solus --profile Alice    # Open directly into a local profile
```

Press **`?`** (or click **`Help [?]`**) anytime inside Solus to view the interactive shortcut guide.

---

## License
Open source under the [MIT License](LICENSE).
