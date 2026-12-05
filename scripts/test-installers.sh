#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_SH="${ROOT_DIR}/install.sh"
INSTALL_PS1="${ROOT_DIR}/install.ps1"
README_MD="${ROOT_DIR}/README.md"

PASS_COUNT=0
FAIL_COUNT=0

TEST_ROOT="$(mktemp -d)"
cleanup() {
  rm -rf "${TEST_ROOT}"
}
trap cleanup EXIT

pass() {
  PASS_COUNT=$((PASS_COUNT + 1))
  printf "\033[1;32mPASS\033[0m %s\n" "$1"
}

fail_test() {
  FAIL_COUNT=$((FAIL_COUNT + 1))
  printf "\033[1;31mFAIL\033[0m %s\n" "$1" >&2
}

assert_eq() {
  local expected="$1" actual="$2" label="$3"
  if [[ "${expected}" == "${actual}" ]]; then
    pass "${label}"
  else
    fail_test "${label} (expected '${expected}', got '${actual}')"
  fi
}

assert_contains() {
  local haystack="$1" needle="$2" label="$3"
  if grep -Fq -- "${needle}" <<<"${haystack}"; then
    pass "${label}"
  else
    fail_test "${label} (missing '${needle}')"
  fi
}

assert_not_contains() {
  local haystack="$1" needle="$2" label="$3"
  if grep -Fq -- "${needle}" <<<"${haystack}"; then
    fail_test "${label} (unexpectedly found '${needle}')"
  else
    pass "${label}"
  fi
}

# Create a hermetic mock sandbox for install.sh tests.
# Usage: setup_sandbox <name> <os> <arch> <present_cmds_csv> [extra_env...]
setup_sandbox() {
  local name="$1"
  local fake_os="$2"
  local fake_arch="$3"
  local present_cmds="$4"

  local sb="${TEST_ROOT}/${name}"
  local mock_bin="${sb}/bin"
  local fake_home="${sb}/home"
  local fake_release="${sb}/release"
  local install_dir="${sb}/install"
  local trace_log="${sb}/trace.log"

  mkdir -p "${mock_bin}" "${fake_home}" "${fake_release}" "${install_dir}"
  : > "${trace_log}"

  # Essential POSIX/coreutils symlinks needed by install.sh
  local util
  for util in bash sh tr awk grep mkdir rm mv cp chmod mktemp cat printf head tail sed dirname basename id; do
    local p
    p="$(command -v "${util}" 2>/dev/null || true)"
    if [[ -n "${p}" ]]; then
      ln -sf "${p}" "${mock_bin}/${util}"
    fi
  done
  if command -v sha256sum >/dev/null 2>&1; then
    ln -sf "$(command -v sha256sum)" "${mock_bin}/sha256sum"
  fi
  if command -v install >/dev/null 2>&1; then
    ln -sf "$(command -v install)" "${mock_bin}/install"
  fi

  # Fake uname
  cat > "${mock_bin}/uname" <<EOF
#!/usr/bin/env bash
case "\${1:-}" in
  -s) echo "${fake_os}" ;;
  -m) echo "${fake_arch}" ;;
  *)  echo "${fake_os}" ;;
esac
EOF
  chmod +x "${mock_bin}/uname"

  # Fake release payloads + valid SHA256SUMS.txt
  local asset
  for asset in solus-linux-x86_64 solus-macos-aarch64 solus-macos-x86_64; do
    printf '#!/usr/bin/env bash\necho "solus-binary-%s"\n' "${asset}" > "${fake_release}/${asset}"
  done
  (cd "${fake_release}" && sha256sum solus-* > SHA256SUMS.txt)

  # Fake curl reading from fake_release directory
  cat > "${mock_bin}/curl" <<EOF
#!/usr/bin/env bash
echo "curl \$*" >> "${trace_log}"
out=""
url=""
while [[ \$# -gt 0 ]]; do
  case "\$1" in
    -o) out="\$2"; shift 2 ;;
    -*) shift ;;
    *) url="\$1"; shift ;;
  esac
done
file="\${url##*/}"
if [[ -f "${fake_release}/\${file}" ]]; then
  if [[ -n "\${out}" ]]; then
    cp "${fake_release}/\${file}" "\${out}"
  else
    cat "${fake_release}/\${file}"
  fi
  exit 0
fi
exit 22
EOF
  chmod +x "${mock_bin}/curl"

  # Fake xattr
  cat > "${mock_bin}/xattr" <<EOF
#!/usr/bin/env bash
echo "xattr \$*" >> "${trace_log}"
exit 0
EOF
  chmod +x "${mock_bin}/xattr"

  # Fake sudo (passes through commands and logs invocation)
  cat > "${mock_bin}/sudo" <<EOF
#!/usr/bin/env bash
echo "sudo \$*" >> "${trace_log}"
if [[ "\${1:-}" == "-n" && "\${2:-}" == "true" ]]; then
  exit "\${MOCK_SUDO_N_EXIT:-0}"
fi
if [[ "\${1:-}" == "-v" ]]; then
  exit 0
fi
exec "\$@"
EOF
  chmod +x "${mock_bin}/sudo"

  # Create requested mock commands
  IFS=',' read -r -a cmds <<< "${present_cmds}"
  local c
  for c in "${cmds[@]}"; do
    [[ -n "${c}" ]] || continue
    case "${c}" in
      apt-get|pacman|dnf|zypper|brew)
        cat > "${mock_bin}/${c}" <<EOF
#!/usr/bin/env bash
echo "${c} \$*" >> "${trace_log}"
if [[ -n "\${MOCK_FAIL_PKG:-}" ]]; then
  for arg in "\$@"; do
    if [[ "\${arg}" == "\${MOCK_FAIL_PKG}" ]]; then
      exit 100
    fi
  done
fi
exit 0
EOF
        chmod +x "${mock_bin}/${c}"
        ;;
      git)
        cat > "${mock_bin}/git" <<EOF
#!/usr/bin/env bash
echo "git \$*" >> "${trace_log}"
# Support 'git clone --depth 1 <url> <dest>' for ani-cli fallback
if [[ "\${1:-}" == "clone" ]]; then
  dest="\${@: -1}"
  mkdir -p "\${dest}"
  printf '#!/usr/bin/env bash\necho ani-cli\n' > "\${dest}/ani-cli"
  chmod +x "\${dest}/ani-cli"
fi
exit 0
EOF
        chmod +x "${mock_bin}/git"
        ;;
      *)
        cat > "${mock_bin}/${c}" <<EOF
#!/usr/bin/env bash
echo "${c} \$*" >> "${trace_log}"
exit 0
EOF
        chmod +x "${mock_bin}/${c}"
        ;;
    esac
  done

  echo "${sb}"
}

run_in_sandbox() {
  local sb="$1"
  shift
  env -i \
    HOME="${sb}/home" \
    PATH="${sb}/bin" \
    SOLUS_BASE_URL="https://mock.local/releases" \
    SOLUS_INSTALL_DIR="${sb}/install" \
    SOLUS_NO_SYSTEM_BREW_PROBE="1" \
    MOCK_FAIL_PKG="${MOCK_FAIL_PKG:-}" \
    MOCK_SUDO_N_EXIT="${MOCK_SUDO_N_EXIT:-0}" \
    SOLUS_FORCE_NO_TTY="${SOLUS_FORCE_NO_TTY:-}" \
    "${sb}/bin/bash" "${INSTALL_SH}" "$@"
}

echo "=== 1. Syntax & Static Checks ==="

if bash -n "${INSTALL_SH}"; then
  pass "install.sh passes bash -n syntax check"
else
  fail_test "install.sh syntax check failed"
fi

python3 - "${INSTALL_PS1}" "${README_MD}" <<'PY' && pass "install.ps1 & README.md static validation passed" || fail_test "install.ps1 & README.md static validation failed"
import re
import sys
from pathlib import Path

ps1_bytes = Path(sys.argv[1]).read_bytes()
assert not ps1_bytes.startswith(b"\xef\xbb\xbf"), "install.ps1 must not have a UTF-8 BOM (breaks PowerShell 5.1 scriptblock::Create)"
ps1_text = ps1_bytes.decode("utf-8")
readme_text = Path(sys.argv[2]).read_text(encoding="utf-8")

# Ensure Scoop installs git BEFORE adding extras bucket
git_idx = ps1_text.find("scoop install git")
extras_idx = ps1_text.find("scoop bucket add extras")
assert git_idx != -1 and extras_idx != -1 and git_idx < extras_idx, (
    "install.ps1 must install git before 'scoop bucket add extras'"
)

# 1. param(...) must be the first non-comment, non-blank statement in install.ps1
lines = [l.strip() for l in ps1_text.splitlines()]
first_code = next((l for l in lines if l and not l.startswith("#")), "")
assert first_code.startswith("param("), f"Expected param(...) first, got: {first_code!r}"

# 2. Balanced braces/parens in install.ps1 (ignoring single/double-quoted strings)
cleaned = re.sub(r"'[^']*'", "''", ps1_text)
cleaned = re.sub(r'"(?:\\.|[^"])*"', '""', cleaned)
for open_ch, close_ch in [("{", "}"), ("(", ")")]:
    assert cleaned.count(open_ch) == cleaned.count(close_ch), (
        f"Unbalanced {open_ch}/{close_ch}: {cleaned.count(open_ch)} vs {cleaned.count(close_ch)}"
    )

# 3. ValidateSet must include all expected Windows terminal options
m = re.search(r"\[ValidateSet\(([^)]+)\)\]", ps1_text)
assert m, "Missing ValidateSet on -Terminal"
vals = {v.strip().strip("'\"") for v in m.group(1).split(",")}
assert vals == {"auto", "wezterm", "rio", "wt", "none"}, f"Unexpected ValidateSet: {vals}"

# 4. Required flags and conflict check in install.ps1
for token in ["[switch]$NoTerminal", "[switch]$DryRun", "Conflicting options", "SHA256SUMS.txt", "wez.wezterm", "raphamorim.rio", "Microsoft.WindowsTerminal"]:
    assert token in ps1_text, f"Missing expected token in install.ps1: {token}"

# 5. README.md must contain all required separated install/update commands & explanations
required_readme = [
    "Homebrew",
    "/opt/homebrew/bin/brew shellenv",
    "--terminal ghostty",
    "--terminal kitty",
    "--no-terminal",
    "-Terminal wezterm",
    "-Terminal rio",
    "-Terminal wt",
    "-NoTerminal",
    "Ghostty",
    "Kitty",
    "WezTerm",
    "Rio",
    "Windows Terminal",
]
for token in required_readme:
    assert token in readme_text, f"Missing expected token in README.md: {token}"
PY

echo ""
echo "=== 2. CLI Argument Parsing & Error Edge Cases ==="

sb="$(setup_sandbox cli_help Linux x86_64 "")"
out="$(run_in_sandbox "${sb}" --help 2>&1)"
assert_contains "${out}" "Usage: install.sh" "--help prints usage and exits 0"

for bad_case in \
  "missing_val:--terminal" \
  "swallowed_flag:--terminal --dry-run" \
  "empty_eq:--terminal=" \
  "invalid_val:--terminal alacritty" \
  "conflict_ghostty:--terminal ghostty --no-terminal" \
  "conflict_reverse:--no-terminal --terminal kitty" \
  "unknown_flag:--does-not-exist"
do
  label="${bad_case%%:*}"
  args="${bad_case#*:}"
  # shellcheck disable=SC2086
  if out="$(run_in_sandbox "${sb}" ${args} 2>&1)"; then
    fail_test "CLI error case '${label}' unexpectedly succeeded"
  else
    pass "CLI error case '${label}' failed cleanly"
  fi
done

echo ""
echo "=== 3. Linux --no-terminal / --update Edge Cases ==="

# All deps installed + --no-terminal => ZERO sudo, ZERO apt-get calls!
sb="$(setup_sandbox linux_noterm_clean Linux x86_64 "apt-get,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
touch "${sb}/home/.bashrc" "${sb}/home/.zshrc"
mkdir -p "${sb}/home/.config/fish"
out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_not_contains "${trace}" "sudo" "Linux --no-terminal with deps present never calls sudo"
assert_not_contains "${trace}" "apt-get" "Linux --no-terminal with deps present never calls apt-get"
assert_eq "solus-binary-solus-linux-x86_64" "$("${sb}/install/solus")" "Linux --no-terminal installs executable solus binary"
assert_contains "${out}" "Verified SHA256 checksum" "Linux install verifies SHA256SUMS.txt"

# Idempotency check on PATH rc files (run a second time with --update)
out2="$(run_in_sandbox "${sb}" --update 2>&1)"
bashrc_count="$(grep -Fc "${sb}/install" "${sb}/home/.bashrc")"
zshrc_count="$(grep -Fc "${sb}/install" "${sb}/home/.zshrc")"
fish_count="$(grep -Fc "${sb}/install" "${sb}/home/.config/fish/config.fish")"
assert_eq "1" "${bashrc_count}" ".bashrc PATH entry is idempotent"
assert_eq "1" "${zshrc_count}" ".zshrc PATH entry is idempotent"
assert_eq "1" "${fish_count}" "config.fish PATH entry is idempotent"

echo ""
echo "=== 4. Linux Terminal Selection & Ghostty Missing-in-Repo Edge Case ==="

# apt-get where ghostty is NOT in default repo (returns exit 100)
sb="$(setup_sandbox linux_apt_ghostty_missing Linux x86_64 "apt-get,git")"
out="$(MOCK_FAIL_PKG=ghostty run_in_sandbox "${sb}" --terminal GHOSTTY 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "apt-get install -y -qq mpv ffmpeg fzf yt-dlp" "apt installs core playback deps separately from ghostty"
assert_contains "${trace}" "apt-get install -y -qq ghostty" "apt attempts ghostty in a separate invocation"
assert_contains "${out}" "https://ghostty.org/docs/install/binary" "missing ghostty in apt prints official binary install link"
assert_eq "solus-binary-solus-linux-x86_64" "$("${sb}/install/solus")" "Solus still installs cleanly when ghostty is unavailable in apt"
assert_eq "ani-cli" "$("${sb}/install/ani-cli")" "ani-cli fallback installs into install_dir"

# pacman with --terminal=ghostty (and missing ani-cli must NOT be passed to pacman)
sb="$(setup_sandbox linux_pacman_ghostty Linux x86_64 "pacman,mpv,ffmpeg,git,fzf,yt-dlp")"
out="$(run_in_sandbox "${sb}" --terminal=ghostty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "pacman -Sy --needed --noconfirm ghostty" "pacman installs ghostty when requested"
assert_not_contains "${trace}" "kitty" "pacman --terminal=ghostty does not install kitty"
assert_not_contains "${trace}" "pacman -Sy --needed --noconfirm ani-cli" "pacman does not request AUR-only ani-cli"
assert_eq "ani-cli" "$("${sb}/install/ani-cli")" "Arch installs ani-cli from git fallback"

# dnf with --terminal kitty
sb="$(setup_sandbox linux_dnf_kitty Linux x86_64 "dnf,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
out="$(run_in_sandbox "${sb}" --terminal kitty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "dnf install -y -q kitty" "dnf installs kitty when requested"

# zypper with --terminal ghostty failing gracefully
sb="$(setup_sandbox linux_zypper_ghostty Linux x86_64 "zypper,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
out="$(MOCK_FAIL_PKG=ghostty run_in_sandbox "${sb}" --terminal ghostty 2>&1)"
assert_contains "${out}" "https://ghostty.org/docs/install/binary" "zypper missing ghostty warns cleanly and succeeds"

# auto mode: skips terminal when ghostty/wezterm already present
sb="$(setup_sandbox linux_auto_has_term Linux x86_64 "apt-get,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli,wezterm")"
out="$(run_in_sandbox "${sb}" 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_not_contains "${trace}" "apt-get" "Linux auto mode skips terminal install when wezterm already exists"

# auto mode: installs kitty when no image terminal is present
sb="$(setup_sandbox linux_auto_no_term Linux x86_64 "apt-get,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
out="$(run_in_sandbox "${sb}" 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "apt-get install -y -qq kitty" "Linux auto mode installs kitty when no image terminal exists"

# Non-interactive sudo failure when deps are missing
sb="$(setup_sandbox linux_no_tty_sudo Linux x86_64 "apt-get")"
if out="$(MOCK_SUDO_N_EXIT=1 SOLUS_FORCE_NO_TTY=1 run_in_sandbox "${sb}" --no-terminal 2>&1)"; then
  fail_test "Non-interactive sudo failure should exit non-zero"
else
  assert_contains "${out}" "sudo requires an interactive terminal" "Non-interactive sudo fails with helpful message"
fi

echo ""
echo "=== 5. macOS Terminal & Homebrew Edge Cases ==="

# macOS --no-terminal with all deps present => never touches brew
sb="$(setup_sandbox macos_noterm Darwin arm64 "brew,mpv,ani-cli,ffmpeg,yt-dlp")"
out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_not_contains "${trace}" "brew" "macOS --no-terminal with deps present never invokes brew"
assert_eq "solus-binary-solus-macos-aarch64" "$("${sb}/install/solus")" "macOS arm64 installs solus-macos-aarch64"
assert_eq "1" "$(grep -Fc "${sb}/install" "${sb}/home/.zshrc")" "macOS creates ~/.zshrc if missing"

# macOS --terminal ghostty installs ghostty cask
sb="$(setup_sandbox macos_ghostty Darwin x86_64 "brew,mpv,ani-cli,ffmpeg,yt-dlp")"
out="$(run_in_sandbox "${sb}" --terminal ghostty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "brew install --cask ghostty" "macOS --terminal ghostty installs ghostty cask"
assert_not_contains "${trace}" "kitty" "macOS --terminal ghostty does not install kitty"

# macOS --terminal ghostty skips cask if ~/Applications/Ghostty.app exists
sb="$(setup_sandbox macos_ghostty_exists Darwin arm64 "brew,mpv,ani-cli,ffmpeg,yt-dlp")"
mkdir -p "${sb}/home/Applications/Ghostty.app"
out="$(run_in_sandbox "${sb}" --terminal ghostty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_not_contains "${trace}" "brew" "macOS skips Ghostty cask when ~/Applications/Ghostty.app exists"

# Factory-reset macOS (with Homebrew + git, NO mpv/ffmpeg/yt-dlp/ani-cli/kitty):
# Must NEVER pass ani-cli to brew (avoids "No available formula with the name ani-cli / ai-cli"),
# must install kitty cask, install ani-cli via git, and install solus cleanly.
sb="$(setup_sandbox macos_fresh_kitty Darwin arm64 "brew,git")"
out="$(MOCK_FAIL_PKG=ani-cli run_in_sandbox "${sb}" --terminal kitty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_contains "${trace}" "brew install mpv ffmpeg yt-dlp" "Fresh macOS installs core Homebrew formulas (mpv, ffmpeg, yt-dlp)"
assert_not_contains "${trace}" "brew install ani-cli" "Fresh macOS never passes ani-cli to brew install"
assert_not_contains "${trace}" "mpv ani-cli" "Fresh macOS never bundles ani-cli into brew formulas"
assert_contains "${trace}" "brew install --cask kitty" "Fresh macOS --terminal kitty installs kitty cask"
assert_eq "ani-cli" "$("${sb}/install/ani-cli")" "Fresh macOS installs ani-cli from GitHub into install_dir"
assert_eq "solus-binary-solus-macos-aarch64" "$("${sb}/install/solus")" "Fresh macOS installs executable solus binary"

# Fresh macOS without git still installs solus cleanly even when optional ani-cli fails
sb="$(setup_sandbox macos_fresh_no_git Darwin arm64 "brew")"
out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"
assert_contains "${out}" "Could not install optional ani-cli helper" "macOS warns gracefully when optional ani-cli cannot be fetched"
assert_eq "solus-binary-solus-macos-aarch64" "$("${sb}/install/solus")" "macOS still installs solus cleanly if optional ani-cli fails"

# Fresh macOS without Homebrew prints clear manual Homebrew + zsh PATH instructions if auto-install fails
sb="$(setup_sandbox macos_no_brew Darwin arm64 "")"
if out="$(SOLUS_FORCE_NO_TTY=1 run_in_sandbox "${sb}" --no-terminal 2>&1)"; then
  fail_test "Fresh macOS with failing Homebrew install should exit non-zero"
else
  assert_contains "${out}" "Homebrew/install/HEAD/install.sh" "Missing Homebrew error shows official Homebrew install command"
  assert_contains "${out}" "/opt/homebrew/bin/brew shellenv" "Missing Homebrew error shows zsh PATH command"
fi

echo ""
echo "=== 6. Dry-Run, Checksum Mismatch & Platform Edge Cases ==="

# --dry-run makes zero modifications
sb="$(setup_sandbox dry_run Linux x86_64 "apt-get")"
out="$(run_in_sandbox "${sb}" --dry-run --terminal ghostty 2>&1)"
trace="$(cat "${sb}/trace.log")"
assert_eq "" "${trace}" "--dry-run executes zero external commands"
if [[ ! -e "${sb}/install/solus" ]]; then
  pass "--dry-run does not write solus binary"
else
  fail_test "--dry-run unexpectedly wrote solus binary"
fi

# SHA256 mismatch aborts and preserves existing binary
sb="$(setup_sandbox bad_sha Linux x86_64 "apt-get,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
printf '#!/usr/bin/env bash\necho "existing-v1"\n' > "${sb}/install/solus"
chmod +x "${sb}/install/solus"
printf '0000000000000000000000000000000000000000000000000000000000000000  solus-linux-x86_64\n' > "${sb}/release/SHA256SUMS.txt"
if out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"; then
  fail_test "SHA256 mismatch unexpectedly succeeded"
else
  assert_contains "${out}" "SHA256 verification failed" "SHA256 mismatch reports clear error"
  assert_eq "existing-v1" "$("${sb}/install/solus")" "SHA256 mismatch preserves existing solus binary"
fi

# Missing SHA256SUMS.txt continues gracefully
sb="$(setup_sandbox no_sha Linux x86_64 "apt-get,mpv,ffmpeg,git,fzf,yt-dlp,ani-cli")"
rm -f "${sb}/release/SHA256SUMS.txt"
out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"
assert_eq "solus-binary-solus-linux-x86_64" "$("${sb}/install/solus")" "Missing SHA256SUMS.txt falls back cleanly"

# Linux aarch64 dry-run succeeds and targets solus-linux-aarch64
sb="$(setup_sandbox linux_arm64 Linux aarch64 "")"
out="$(run_in_sandbox "${sb}" --dry-run --no-terminal 2>&1)"
assert_contains "${out}" "solus-linux-aarch64" "Linux aarch64 dry-run targets solus-linux-aarch64 cleanly"

# Unsupported OS/arch suggests cargo install
sb="$(setup_sandbox freebsd_x64 FreeBSD x86_64 "")"
if out="$(run_in_sandbox "${sb}" --no-terminal 2>&1)"; then
  fail_test "FreeBSD x86_64 unexpectedly succeeded"
else
  assert_contains "${out}" "cargo install" "Unsupported OS/arch suggests cargo install"
fi

echo ""
echo "=========================================="
printf "Results: %d passed, %d failed\n" "${PASS_COUNT}" "${FAIL_COUNT}"
echo "=========================================="
[[ "${FAIL_COUNT}" -eq 0 ]]
