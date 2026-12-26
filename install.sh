#!/usr/bin/env bash
set -euo pipefail

REPO="${SOLUS_REPO:-abdullah-binmadhi/Solus}"
TAG="${SOLUS_TAG:-}"
if [[ -n "${SOLUS_BASE_URL:-}" ]]; then
  BASE_URL="${SOLUS_BASE_URL%/}"
elif [[ -n "${TAG}" ]]; then
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
else
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

TERMINAL_CHOICE="auto" # auto | ghostty | kitty | none
TERMINAL_EXPLICIT=0
NO_TERMINAL_FLAG=0
DRY_RUN=0
PATH_UPDATED=0
TMP_DIR=""

info()  { printf "\033[1;35m▸\033[0m %s\n" "$*"; }
ok()    { printf "\033[1;32m✓\033[0m %s\n" "$*"; }
warn()  { printf "\033[1;33m!\033[0m %s\n" "$*" >&2; }
fail()  { printf "\033[1;31m✗\033[0m %s\n" "$*" >&2; exit 1; }

cleanup() {
  if [[ -n "${TMP_DIR}" && -d "${TMP_DIR}" ]]; then
    rm -rf "${TMP_DIR}"
  fi
}
trap cleanup EXIT

usage() {
  cat <<'EOF'
Usage: install.sh [OPTIONS]

Install or update Solus and its playback dependencies (mpv, ani-cli, ffmpeg, yt-dlp).

Options:
  --terminal <name>   Install a recommended image-capable terminal alongside Solus.
                      Supported values: ghostty, kitty, auto, none (default: auto)
  --no-terminal       Install or update Solus and playback tools without installing a terminal.
  --update            Alias for --no-terminal.
  --dry-run           Print planned actions without making any changes.
  -h, --help          Show this help message and exit.

Examples:
  curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal ghostty
  curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --terminal kitty
  curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.sh | bash -s -- --no-terminal
EOF
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1
}

normalize_lower() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
}

validate_terminal_value() {
  local val="$1"
  case "${val}" in
    ghostty|kitty|auto|none) return 0 ;;
    *)
      fail "Invalid --terminal value '${val}'. Expected one of: ghostty, kitty, auto, none."
      ;;
  esac
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --terminal)
        if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
          fail "Option --terminal requires a value (ghostty, kitty, auto, or none)."
        fi
        TERMINAL_CHOICE="$(normalize_lower "$2")"
        validate_terminal_value "${TERMINAL_CHOICE}"
        TERMINAL_EXPLICIT=1
        shift 2
        ;;
      --terminal=*)
        local raw_val="${1#*=}"
        if [[ -z "${raw_val}" ]]; then
          fail "Option --terminal= requires a value (ghostty, kitty, auto, or none)."
        fi
        TERMINAL_CHOICE="$(normalize_lower "${raw_val}")"
        validate_terminal_value "${TERMINAL_CHOICE}"
        TERMINAL_EXPLICIT=1
        shift
        ;;
      --no-terminal|--update)
        NO_TERMINAL_FLAG=1
        shift
        ;;
      --dry-run)
        DRY_RUN=1
        shift
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        fail "Unknown option: $1 (run with --help for usage)"
        ;;
    esac
  done

  if [[ "${NO_TERMINAL_FLAG}" -eq 1 ]]; then
    if [[ "${TERMINAL_EXPLICIT}" -eq 1 && "${TERMINAL_CHOICE}" != "none" && "${TERMINAL_CHOICE}" != "auto" ]]; then
      fail "Conflicting options: cannot combine --terminal ${TERMINAL_CHOICE} with --no-terminal / --update."
    fi
    TERMINAL_CHOICE="none"
  fi
}

OS="$(uname -s)"
ARCH="$(uname -m)"

detect_asset() {
  case "${OS}:${ARCH}" in
    Darwin:arm64|Darwin:aarch64) echo "solus-macos-aarch64" ;;
    Darwin:x86_64)               echo "solus-macos-x86_64" ;;
    Linux:x86_64|Linux:amd64)    echo "solus-linux-x86_64" ;;
    Linux:aarch64|Linux:arm64)   echo "solus-linux-aarch64" ;;
    *)
      fail "Unsupported platform (${OS}/${ARCH}). Build from source with: cargo install --git https://github.com/${REPO}.git"
      ;;
  esac
}

has_ghostty() {
  need_cmd ghostty \
    || { [[ "${OS}" == "Darwin" ]] && { [[ -d "/Applications/Ghostty.app" ]] || [[ -d "${HOME}/Applications/Ghostty.app" ]]; }; }
}

has_kitty() {
  need_cmd kitty \
    || { [[ "${OS}" == "Darwin" ]] && { [[ -d "/Applications/kitty.app" ]] || [[ -d "${HOME}/Applications/kitty.app" ]]; }; }
}

has_image_terminal() {
  has_ghostty \
    || has_kitty \
    || need_cmd wezterm \
    || need_cmd foot \
    || { [[ "${OS}" == "Darwin" ]] && { [[ -d "/Applications/WezTerm.app" ]] || [[ -d "${HOME}/Applications/WezTerm.app" ]]; }; }
}

# Prints the terminal package to install ("ghostty" or "kitty"), or empty if none needed.
resolve_terminal_to_install() {
  case "${TERMINAL_CHOICE}" in
    none)
      echo ""
      ;;
    ghostty)
      if has_ghostty; then
        echo ""
      else
        echo "ghostty"
      fi
      ;;
    kitty)
      if has_kitty; then
        echo ""
      else
        echo "kitty"
      fi
      ;;
    auto)
      if has_image_terminal; then
        echo ""
      else
        echo "kitty"
      fi
      ;;
  esac
}

find_brew_bin() {
  if need_cmd brew; then
    command -v brew
  elif [[ -z "${SOLUS_NO_SYSTEM_BREW_PROBE:-}" && -x /opt/homebrew/bin/brew ]]; then
    echo "/opt/homebrew/bin/brew"
  elif [[ -z "${SOLUS_NO_SYSTEM_BREW_PROBE:-}" && -x /usr/local/bin/brew ]]; then
    echo "/usr/local/bin/brew"
  fi
}

persist_brew_shellenv() {
  local brew_bin="$1"
  [[ -n "${brew_bin}" && -x "${brew_bin}" ]] || return 0
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    info "[dry-run] Would ensure ${brew_bin} shellenv is in ~/.zshrc"
    return 0
  fi

  local brew_dir
  brew_dir="$(dirname "${brew_bin}")"
  local line="eval \"\$(${brew_bin} shellenv)\""

  if [[ -f "${HOME}/.zprofile" ]] && grep -Fq "${brew_bin}" "${HOME}/.zprofile"; then
    :
  elif [[ -f "${HOME}/.zshrc" ]] && grep -Fq "${brew_bin}" "${HOME}/.zshrc"; then
    :
  elif [[ ! -f "${HOME}/.zshrc" ]]; then
    printf '# Added by Solus installer\n%s\n' "${line}" > "${HOME}/.zshrc"
    PATH_UPDATED=1
  else
    printf '\n# Added by Solus installer\n%s\n' "${line}" >> "${HOME}/.zshrc"
    PATH_UPDATED=1
  fi

  case ":${PATH}:" in
    *":${brew_dir}:"*) ;;
    *) export PATH="${brew_dir}:${PATH}" ;;
  esac
}

install_macos_deps() {
  # If Homebrew is already installed on disk but not yet loaded into PATH (common on fresh Macs),
  # load its shellenv first so existing Homebrew formulas are detected and persisted to ~/.zshrc.
  local brew_bin=""
  brew_bin="$(find_brew_bin || true)"
  if [[ -n "${brew_bin}" ]] && ! need_cmd brew; then
    if [[ "${DRY_RUN}" -eq 0 ]]; then
      eval "$("${brew_bin}" shellenv)"
      persist_brew_shellenv "${brew_bin}"
    fi
  fi

  # Only request formulas that exist in homebrew-core (ani-cli is NOT in homebrew-core
  # and is installed separately from GitHub so Homebrew never aborts with "Did you mean ai-cli?").
  local formulas=()
  need_cmd mpv     || formulas+=(mpv)
  need_cmd ffmpeg  || formulas+=(ffmpeg)
  need_cmd yt-dlp  || formulas+=(yt-dlp)

  local want_term
  want_term="$(resolve_terminal_to_install)"

  if (( ${#formulas[@]} == 0 )) && [[ -z "${want_term}" ]]; then
    if [[ "${TERMINAL_CHOICE}" == "none" ]]; then
      info "Playback dependencies already installed; skipping terminal install (--no-terminal)."
    else
      info "Playback dependencies and terminal already installed."
    fi
    return 0
  fi

  if ! need_cmd brew; then
    if [[ "${DRY_RUN}" -eq 1 ]]; then
      info "[dry-run] Would install Homebrew"
    else
      info "Homebrew not found — installing Homebrew (this may prompt for your macOS password)..."
      if [[ "${EUID:-$(id -u)}" -ne 0 ]] && need_cmd sudo && [[ -e /dev/tty && -z "${SOLUS_FORCE_NO_TTY:-}" ]] && ! sudo -n true 2>/dev/null; then
        sudo -v < /dev/tty || true
      fi
      local brew_install_script=""
      if ! brew_install_script="$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)" \
        || [[ -z "${brew_install_script}" ]] \
        || ! NONINTERACTIVE=1 /bin/bash -c "${brew_install_script}"; then
        fail $'Homebrew installation failed.\n  Please install Homebrew manually first:\n    /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"\n  Then add it to your zsh PATH (Apple Silicon):\n    echo '\''eval "$(/opt/homebrew/bin/brew shellenv)"'\'' >> ~/.zshrc && eval "$(/opt/homebrew/bin/brew shellenv)"\n  Then re-run the Solus install command.'
      fi
      brew_bin="$(find_brew_bin || true)"
      if [[ -z "${brew_bin}" ]]; then
        fail $'Homebrew was not found in PATH after installation.\n  Run:\n    echo '\''eval "$(/opt/homebrew/bin/brew shellenv)"'\'' >> ~/.zshrc && eval "$(/opt/homebrew/bin/brew shellenv)"\n  (On Intel Macs use /usr/local/bin/brew), then re-run the Solus install command.'
      fi
      eval "$("${brew_bin}" shellenv)"
      persist_brew_shellenv "${brew_bin}"
    fi
  fi

  if (( ${#formulas[@]} > 0 )); then
    if [[ "${DRY_RUN}" -eq 1 ]]; then
      info "[dry-run] Would run: brew install ${formulas[*]}"
    else
      info "Installing playback dependencies (${formulas[*]})..."
      brew install "${formulas[@]}"
    fi
  fi

  if [[ -n "${want_term}" ]]; then
    if [[ "${DRY_RUN}" -eq 1 ]]; then
      info "[dry-run] Would run: brew install --cask ${want_term}"
    else
      info "Installing ${want_term} terminal for crisp HD cover art..."
      brew install --cask "${want_term}" || warn "Could not auto-install ${want_term} (Solus will still run in your current terminal)."
    fi
  fi
}

install_ani_cli_from_git() {
  local bin_dir="$1"
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    info "[dry-run] Would install ani-cli from GitHub into ${bin_dir}/ani-cli"
    return 0
  fi
  local ani_tmp
  ani_tmp="$(mktemp -d)"
  info "Installing optional ani-cli helper..."
  if need_cmd git && git clone --depth 1 https://github.com/pystardust/ani-cli.git "${ani_tmp}/ani-cli" >/dev/null 2>&1; then
    mkdir -p "${bin_dir}"
    install -m 755 "${ani_tmp}/ani-cli/ani-cli" "${bin_dir}/ani-cli"
  elif need_cmd curl && curl -fsSL https://raw.githubusercontent.com/pystardust/ani-cli/master/ani-cli -o "${ani_tmp}/ani-cli-script" >/dev/null 2>&1; then
    mkdir -p "${bin_dir}"
    install -m 755 "${ani_tmp}/ani-cli-script" "${bin_dir}/ani-cli"
  else
    warn "Could not install optional ani-cli helper (Solus built-in providers still work without it)."
  fi
  rm -rf "${ani_tmp}"
}

install_linux_terminal_pkg() {
  local pm="$1"
  local sudo_cmd="$2"
  local term="$3"

  [[ -n "${term}" ]] || return 0

  if [[ "${DRY_RUN}" -eq 1 ]]; then
    info "[dry-run] Would install terminal '${term}' via ${pm}"
    return 0
  fi

  info "Installing ${term} terminal for crisp HD cover art..."
  case "${pm}" in
    apt-get)
      if ! ${sudo_cmd} apt-get install -y -qq "${term}"; then
        if [[ "${term}" == "ghostty" ]]; then
          warn "Ghostty is not in your default apt repository — install it from https://ghostty.org/docs/install/binary (or re-run with --terminal kitty)."
        else
          warn "Could not install ${term} via apt (Solus will still run in your current terminal)."
        fi
      fi
      ;;
    pacman)
      if ! ${sudo_cmd} pacman -Syu --needed --noconfirm "${term}"; then
        warn "Could not install ${term} via pacman (Solus will still run in your current terminal)."
      fi
      ;;
    dnf)
      if ! ${sudo_cmd} dnf install -y -q "${term}"; then
        if [[ "${term}" == "ghostty" ]]; then
          warn "Ghostty is not in your default Fedora repository — install it from https://ghostty.org/docs/install/binary (or re-run with --terminal kitty)."
        else
          warn "Could not install ${term} via dnf (Solus will still run in your current terminal)."
        fi
      fi
      ;;
    zypper)
      if ! ${sudo_cmd} zypper --non-interactive install "${term}"; then
        if [[ "${term}" == "ghostty" ]]; then
          warn "Ghostty is not in your default openSUSE repository — install it from https://ghostty.org/docs/install/binary (or re-run with --terminal kitty)."
        else
          warn "Could not install ${term} via zypper (Solus will still run in your current terminal)."
        fi
      fi
      ;;
  esac
}

install_linux_deps() {
  local install_dir="$1"
  local pm=""
  if need_cmd apt-get; then
    pm="apt-get"
  elif need_cmd pacman; then
    pm="pacman"
  elif need_cmd dnf; then
    pm="dnf"
  elif need_cmd zypper; then
    pm="zypper"
  fi

  local missing_core=()
  need_cmd mpv    || missing_core+=(mpv)
  need_cmd ffmpeg || missing_core+=(ffmpeg)
  need_cmd curl   || missing_core+=(curl)
  need_cmd git    || missing_core+=(git)
  need_cmd fzf    || missing_core+=(fzf)
  need_cmd yt-dlp || missing_core+=(yt-dlp)

  local want_term
  want_term="$(resolve_terminal_to_install)"

  if (( ${#missing_core[@]} == 0 )) && [[ -z "${want_term}" ]]; then
    if [[ "${TERMINAL_CHOICE}" == "none" ]]; then
      info "Playback dependencies already installed; skipping terminal install (--no-terminal)."
    else
      info "Playback dependencies and terminal already installed."
    fi
  elif [[ -z "${pm}" ]]; then
    warn "Unknown Linux package manager — please ensure mpv, ani-cli, ffmpeg, curl, fzf, and yt-dlp are installed."
    if [[ -n "${want_term}" ]]; then
      warn "Please install ${want_term} manually using your distribution's package manager."
    fi
  else
    local needed_summary=()
    if (( ${#missing_core[@]} > 0 )); then
      needed_summary+=("${missing_core[@]}")
    fi
    if [[ -n "${want_term}" ]]; then
      needed_summary+=("${want_term}")
    fi

    local sudo_cmd=""
    if [[ "${DRY_RUN}" -eq 0 && "${EUID:-$(id -u)}" -ne 0 ]] && need_cmd sudo; then
      if ! sudo -n true 2>/dev/null; then
        if [[ -e /dev/tty && -z "${SOLUS_FORCE_NO_TTY:-}" ]]; then
          info "Administrator privileges required to install system packages (${needed_summary[*]})..."
          sudo -v < /dev/tty
        else
          fail "sudo requires an interactive terminal to install (${needed_summary[*]}). Download and run ./install.sh locally instead."
        fi
      fi
      sudo_cmd="sudo"
    fi

    if (( ${#missing_core[@]} > 0 )); then
      if [[ "${DRY_RUN}" -eq 1 ]]; then
        info "[dry-run] Would install playback dependencies (${missing_core[*]}) via ${pm}"
      else
        case "${pm}" in
          apt-get)
            info "Installing playback dependencies via apt (${missing_core[*]})..."
            ${sudo_cmd} apt-get update -qq
            ${sudo_cmd} apt-get install -y -qq "${missing_core[@]}" || warn "Some apt packages could not be installed."
            ;;
          pacman)
            info "Installing playback dependencies via pacman (${missing_core[*]})..."
            # Avoid partial upgrades on Arch (prevents broken mpv shared library mismatches like libx265)
            # and respect AUR mpv variants (e.g. mpv-git) if already installed and working.
            local pacman_pkgs=()
            for p in "${missing_core[@]}"; do
              if [[ "${p}" == "mpv" ]] && pacman -Q mpv-git >/dev/null 2>&1; then
                info "Detected AUR mpv-git — keeping existing mpv package."
                continue
              fi
              pacman_pkgs+=("${p}")
            done
            if [[ "${#pacman_pkgs[@]}" -gt 0 ]]; then
              ${sudo_cmd} pacman -Syu --needed --noconfirm "${pacman_pkgs[@]}" || warn "Some pacman packages could not be installed."
            fi
            ;;
          dnf)
            info "Installing playback dependencies via dnf (${missing_core[*]})..."
            local fver
            fver="$(rpm -E %fedora 2>/dev/null || echo '')"
            if [[ -n "${fver}" ]]; then
              ${sudo_cmd} dnf install -y -q \
                "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-${fver}.noarch.rpm" \
                "https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-${fver}.noarch.rpm" >/dev/null 2>&1 || true
            fi
            ${sudo_cmd} dnf install -y -q "${missing_core[@]}" || warn "Some dnf packages could not be installed."
            ;;
          zypper)
            info "Installing playback dependencies via zypper (${missing_core[*]})..."
            ${sudo_cmd} zypper --non-interactive install "${missing_core[@]}" || warn "Some zypper packages could not be installed."
            ;;
        esac
      fi
    fi

    # Install terminal separately so an unavailable repo package (e.g., ghostty on apt/dnf)
    # never aborts core playback dependency installation.
    install_linux_terminal_pkg "${pm}" "${sudo_cmd}" "${want_term}"
  fi

  if ! need_cmd ani-cli; then
    install_ani_cli_from_git "${install_dir}"
  fi
}

pick_install_dir() {
  if [[ -n "${SOLUS_INSTALL_DIR:-}" ]]; then
    if [[ "${DRY_RUN}" -eq 0 ]]; then
      mkdir -p "${SOLUS_INSTALL_DIR}"
    fi
    echo "${SOLUS_INSTALL_DIR}"
    return 0
  fi

  if [[ -d "/opt/homebrew/bin" && -w "/opt/homebrew/bin" ]]; then
    echo "/opt/homebrew/bin"
  elif [[ -d "/usr/local/bin" && -w "/usr/local/bin" ]]; then
    echo "/usr/local/bin"
  else
    if [[ "${DRY_RUN}" -eq 0 ]]; then
      mkdir -p "${HOME}/.local/bin"
    fi
    echo "${HOME}/.local/bin"
  fi
}

ensure_path_rc() {
  local dir="$1"
  case ":${PATH}:" in
    *":${dir}:"*) return 0 ;;
  esac

  if [[ "${DRY_RUN}" -eq 1 ]]; then
    info "[dry-run] Would ensure ${dir} is in shell PATH rc files"
    return 0
  fi

  local line="export PATH=\"${dir}:\$PATH\""
  for rc in "${HOME}/.zshrc" "${HOME}/.bashrc" "${HOME}/.profile"; do
    if [[ -f "${rc}" ]] && ! grep -Fq "${dir}" "${rc}"; then
      printf '\n# Added by Solus installer\n%s\n' "${line}" >> "${rc}"
      PATH_UPDATED=1
    fi
  done

  if [[ "${OS}" == "Darwin" && ! -f "${HOME}/.zshrc" ]]; then
    printf '# Added by Solus installer\n%s\n' "${line}" >> "${HOME}/.zshrc"
    PATH_UPDATED=1
  fi

  if [[ -d "${HOME}/.config/fish" ]]; then
    local fish_cfg="${HOME}/.config/fish/config.fish"
    if [[ ! -f "${fish_cfg}" ]] || ! grep -Fq "${dir}" "${fish_cfg}"; then
      printf '\n# Added by Solus installer\nfish_add_path "%s"\n' "${dir}" >> "${fish_cfg}"
      PATH_UPDATED=1
    fi
  fi

  export PATH="${dir}:${PATH}"
}

verify_sha256_if_available() {
  local file_path="$1"
  local asset_name="$2"
  local sums_file="$3"

  if ! curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${sums_file}" 2>/dev/null; then
    return 0
  fi

  local expected_sha
  expected_sha="$(awk -v a="${asset_name}" '$2 == a || $2 == ("*" a) { print tolower($1); exit }' "${sums_file}")"
  [[ -n "${expected_sha}" ]] || return 0

  local actual_sha=""
  if need_cmd sha256sum; then
    actual_sha="$(sha256sum "${file_path}" | awk '{print tolower($1)}')"
  elif need_cmd shasum; then
    actual_sha="$(shasum -a 256 "${file_path}" | awk '{print tolower($1)}')"
  else
    return 0
  fi

  if [[ "${actual_sha}" != "${expected_sha}" ]]; then
    fail "SHA256 verification failed for ${asset_name} (expected ${expected_sha}, got ${actual_sha}). Existing installation was not modified."
  fi

  ok "Verified SHA256 checksum (${actual_sha:0:12}...)"
}

print_launch_hint() {
  if [[ "${PATH_UPDATED}" -eq 1 && "${DRY_RUN}" -eq 0 ]]; then
    if [[ "${OS}" == "Darwin" ]]; then
      printf "\n  \033[1;33mNote:\033[0m Updated ~/.zshrc PATH — open a new terminal window (or run \033[1msource ~/.zshrc\033[0m) first.\n"
    else
      printf "\n  \033[1;33mNote:\033[0m Updated your shell PATH — open a new terminal window (or reload your shell config) first.\n"
    fi
  fi
  case "${TERMINAL_CHOICE}" in
    ghostty)
      printf "\n  Open \033[1mGhostty\033[0m and run \033[1;36msolus\033[0m to launch.\n\n"
      ;;
    kitty)
      printf "\n  Open \033[1mKitty\033[0m and run \033[1;36msolus\033[0m to launch.\n\n"
      ;;
    none)
      printf "\n  Run \033[1;36msolus\033[0m in your terminal to launch.\n\n"
      ;;
    *)
      printf "\n  Open \033[1mGhostty\033[0m, \033[1mKitty\033[0m, or \033[1mWezTerm\033[0m and run \033[1;36msolus\033[0m to launch.\n\n"
      ;;
  esac
}

main() {
  parse_args "$@"

  local asset
  asset="$(detect_asset)"

  info "Setting up Solus (${OS} ${ARCH}, terminal: ${TERMINAL_CHOICE})..."

  local install_dir
  if [[ "${OS}" == "Darwin" ]]; then
    # Run macOS dependency setup BEFORE pick_install_dir so /opt/homebrew/bin exists
    # on a fresh Mac instead of falling back to ~/.local/bin.
    install_macos_deps
    install_dir="$(pick_install_dir)"
    if ! need_cmd ani-cli; then
      install_ani_cli_from_git "${install_dir}"
    fi
  else
    install_dir="$(pick_install_dir)"
    install_linux_deps "${install_dir}"
  fi

  local target="${install_dir}/solus"
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    info "[dry-run] Would download ${BASE_URL}/${asset} -> ${target}"
    ensure_path_rc "${install_dir}"
    ok "[dry-run] Solus dry run complete (no changes were made)"
    print_launch_hint
    return 0
  fi

  TMP_DIR="$(mktemp -d)"
  local tmp_bin="${TMP_DIR}/${asset}"
  local tmp_sums="${TMP_DIR}/SHA256SUMS.txt"

  info "Downloading ${asset}..."
  if ! curl -fsSL "${BASE_URL}/${asset}" -o "${tmp_bin}"; then
    if [[ "${OS}:${ARCH}" == "Linux:aarch64" || "${OS}:${ARCH}" == "Linux:arm64" ]]; then
      warn "Prebuilt ${asset} is not attached to this release — building Solus from source with Cargo..."
      if [[ -f "${HOME}/.cargo/env" ]]; then
        # shellcheck disable=SC1091
        . "${HOME}/.cargo/env"
      fi
      if ! need_cmd cargo; then
        info "Installing Rust toolchain via rustup..."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path
        # shellcheck disable=SC1091
        . "${HOME}/.cargo/env"
      fi
      cargo install --git "https://github.com/${REPO}.git" --force
      local cargo_bin="${CARGO_HOME:-${HOME}/.cargo}/bin/solus"
      mkdir -p "${install_dir}"
      cp -f "${cargo_bin}" "${target}"
      chmod +x "${target}"
      ensure_path_rc "${install_dir}"
      ok "Solus built from source and installed to ${target}"
      print_launch_hint
      return 0
    fi
    fail "Could not download ${BASE_URL}/${asset}. Check your internet connection or build from source with: cargo install --git https://github.com/${REPO}.git"
  fi
  verify_sha256_if_available "${tmp_bin}" "${asset}" "${tmp_sums}"

  chmod +x "${tmp_bin}"
  if [[ "${OS}" == "Darwin" ]]; then
    xattr -d com.apple.quarantine "${tmp_bin}" >/dev/null 2>&1 || true
  fi

  mkdir -p "${install_dir}"
  mv -f "${tmp_bin}" "${target}"

  ensure_path_rc "${install_dir}"

  ok "Solus installed to ${target}"
  print_launch_hint
}

main "$@"
