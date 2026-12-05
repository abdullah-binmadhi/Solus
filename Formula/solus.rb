class Solus < Formula
  desc "High-definition terminal anime theatre, discovery crucible, and AniList/MAL companion"
  homepage "https://github.com/abdullah-binmadhi/Solus"
  version "1.0.9-rolling"

  if Hardware::CPU.arm?
    url "https://github.com/abdullah-binmadhi/Solus/releases/download/v1.0.9-rolling/solus-macos-aarch64"
  else
    url "https://github.com/abdullah-binmadhi/Solus/releases/download/v1.0.9-rolling/solus-macos-x86_64"
  end

  depends_on "ffmpeg"
  depends_on "mpv"
  depends_on "yt-dlp"

  def install
    bin.install Dir["solus-macos-*"].first => "solus"
  end

  def caveats
    <<~EOS
      Solus uses mpv, ffmpeg, and yt-dlp for playback and downloads (installed automatically).
      Optional legacy fallback helper (ani-cli is not in homebrew-core):
        brew tap pystardust/ani-cli https://github.com/pystardust/ani-cli.git
        brew install ani-cli

      For the best experience with full cover art and episode previews, run Solus in Ghostty or Kitty:
        brew install --cask ghostty
        # or: brew install --cask kitty

      In the app:
      - press s for Settings & AniList Sync
      - press ! for Setup / dependency status
      - press ? for keyboard shortcuts
    EOS
  end

  test do
    assert_predicate bin/"solus", :exist?
  end
end
