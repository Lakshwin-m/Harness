#!/usr/bin/env bash
set -euo pipefail

if [ "$(uname -s)" != "Linux" ]; then
  echo "setup-wsl.sh must run inside Linux/WSL." >&2
  exit 1
fi

# WSL launched from Windows can inherit a Windows-style HOME. Use the Linux account home.
if [ -z "${HOME:-}" ] || [[ "$HOME" != /* ]] || [ ! -d "$HOME" ]; then
  HOME="$(getent passwd "$(id -u)" | cut -d: -f6)"
fi
export HOME
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

sudo_available() {
  if [ -t 0 ]; then
    return 0
  fi
  sudo -n true 2>/dev/null
}

ensure_system_deps() {
  local missing=()
  local cmd
  for cmd in git curl bwrap; do
    command -v "$cmd" >/dev/null 2>&1 || missing+=("$cmd")
  done
  if ((${#missing[@]} == 0)) && command -v cc >/dev/null 2>&1; then
    return
  fi

  if command -v apt-get >/dev/null 2>&1 && [ "${HARNESS_SKIP_APT:-0}" != "1" ] && sudo_available; then
    echo "Installing system packages (sudo may prompt for your password)..."
    sudo apt-get update
    sudo apt-get install -y build-essential git bubblewrap curl
  else
    echo "Warning: could not run apt-get (missing: ${missing[*]:-cc}); continuing without it." >&2
  fi

  for cmd in git curl bwrap; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
      echo "Missing required command '$cmd' and automatic installation is unavailable." >&2
      exit 1
    fi
  done
}

install_zig_fallback() {
  local version="0.14.1"
  local url="https://ziglang.org/download/${version}/zig-x86_64-linux-${version}.tar.xz"
  local zig_dir="$HOME/.local/opt/zig"
  mkdir -p "$HOME/.local/opt" "$HOME/.local/bin" "$HOME/.cargo"

  local current_version=""
  if [ -x "$zig_dir/zig" ]; then
    current_version="$("$zig_dir/zig" version 2>/dev/null || true)"
  fi
  if [ "$current_version" != "$version" ]; then
    echo "No compatible C compiler found; installing Zig ${version} under ~/.local/opt for the build toolchain."
    local tmp
    tmp="$(mktemp -d)"
    curl -fL --retry 3 --max-time 600 -o "$tmp/zig.tar.xz" "$url"
    tar -xJf "$tmp/zig.tar.xz" -C "$tmp"
    rm -rf "$zig_dir"
    mv "$tmp/zig-x86_64-linux-${version}" "$zig_dir"
    rm -rf "$tmp"
  fi

  cat > "$HOME/.local/bin/zig-cc" <<'EOF'
#!/usr/bin/env bash
args=()
for arg in "$@"; do
  case "$arg" in
    --target=x86_64-unknown-linux-gnu)
      args+=("--target=x86_64-linux-gnu")
      ;;
    *)
      args+=("$arg")
      ;;
  esac
done
exec "$HOME/.local/opt/zig/zig" cc "${args[@]}"
EOF
  chmod +x "$HOME/.local/bin/zig-cc"

  if [ ! -e "$HOME/.cargo/config.toml" ]; then
    cat > "$HOME/.cargo/config.toml" <<EOF
[target.x86_64-unknown-linux-gnu]
linker = "$HOME/.local/bin/zig-cc"

[env]
CC_x86_64_unknown_linux_gnu = "$HOME/.local/bin/zig-cc"
EOF
  fi
}

install_rust() {
  if [ ! -x "$HOME/.cargo/bin/rustc" ]; then
    echo "Installing Rust via rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable
  fi
  local rc
  for rc in "$HOME/.bashrc" "$HOME/.profile"; do
    touch "$rc"
    if ! grep -qs 'cargo/env' "$rc"; then
      printf '\n. "$HOME/.cargo/env"\n' >> "$rc"
    fi
  done
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
  rustup component add rustfmt clippy >/dev/null 2>&1 || true
}

install_node_and_browser() {
  if [ ! -s "$HOME/.nvm/nvm.sh" ]; then
    echo "Installing nvm..."
    curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/v0.42.0/install.sh | bash
  fi
  export NVM_DIR="$HOME/.nvm"
  # shellcheck disable=SC1091
  . "$NVM_DIR/nvm.sh"
  if ! command -v node >/dev/null 2>&1; then
    nvm install --lts
  fi
  nvm alias default 'lts/*' >/dev/null 2>&1 || true
  nvm use default >/dev/null 2>&1 || true

  if ! command -v agent-browser >/dev/null 2>&1; then
    echo "Installing agent-browser..."
    npm install -g agent-browser
  fi

  if [ "${HARNESS_SKIP_BROWSER_INSTALL:-0}" != "1" ] \
    && ! compgen -G "$HOME/.agent-browser/browsers/*" >/dev/null 2>&1; then
    if sudo_available; then
      agent-browser install --with-deps
    else
      agent-browser install
    fi
  fi
}

ensure_dirs() {
  mkdir -p "$HOME/projects" "$HOME/.config/harness" \
    "$HOME/.harness/audit" "$HOME/.harness/sessions" "$HOME/.harness/logs"
  chmod 700 "$HOME/.config/harness" "$HOME/.harness" \
    "$HOME/.harness/audit" "$HOME/.harness/sessions" "$HOME/.harness/logs"
  if [ ! -e "$HOME/.config/harness/harness.toml" ]; then
    install -m 644 "$ROOT/config/harness.toml" "$HOME/.config/harness/harness.toml"
  fi
  if [ ! -e "$HOME/.config/harness/keys.env" ]; then
    : > "$HOME/.config/harness/keys.env"
  fi
  chmod 600 "$HOME/.config/harness/keys.env"
  # A permissive keys.env is a configuration error in the harness; fix it here as well.
  if [ "$(stat -c '%a' "$HOME/.config/harness/keys.env")" != "600" ]; then
    chmod 600 "$HOME/.config/harness/keys.env"
  fi
}

main() {
  ensure_system_deps
  if ! command -v cc >/dev/null 2>&1; then
    install_zig_fallback
  fi
  install_rust
  install_node_and_browser
  ensure_dirs

  echo
  echo "Setup complete."
  echo "  config:   $HOME/.config/harness/harness.toml"
  echo "  keys:     $HOME/.config/harness/keys.env (chmod 600, add OPENROUTER_API_KEY / GEMINI_API_KEY)"
  echo "  state:    $HOME/.harness"
  echo "  rust:     $(rustc --version)"
  echo "  node:     $(node --version)"
  echo "  browser:  $(agent-browser --version 2>/dev/null || echo 'installed')"
}

main "$@"
