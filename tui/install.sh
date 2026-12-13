#!/usr/bin/env sh
# Build and install the redhawk binary for the current user.
set -eu

cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust is required. Install it from https://rustup.rs and re-run." >&2
  exit 1
fi
if [ "$(uname -s)" = "Darwin" ] && ! xcode-select -p >/dev/null 2>&1; then
  echo "Xcode Command Line Tools are required on macOS: xcode-select --install" >&2
  exit 1
fi

cargo build --release

BIN_DIR="${HOME}/.local/bin"
mkdir -p "$BIN_DIR"
install -m 755 target/release/redhawk "$BIN_DIR/redhawk"

case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *)
    case "$(basename "${SHELL:-sh}")" in
      zsh)  RC="${HOME}/.zshrc" ;;
      bash) RC="${HOME}/.bashrc" ;;
      fish)
        FISH_DIR="${HOME}/.config/fish/conf.d"
        mkdir -p "$FISH_DIR"
        printf 'fish_add_path %s\n' "$BIN_DIR" > "$FISH_DIR/redhawk.fish"
        RC=""
        echo "Added $BIN_DIR to PATH in $FISH_DIR/redhawk.fish"
        ;;
      *)    RC="${HOME}/.profile" ;;
    esac
    if [ -n "$RC" ]; then
      # Only append once, even if the installer is re-run.
      if ! grep -qsF "redhawk:${BIN_DIR}" "$RC"; then
        printf '\n# redhawk:%s\nexport PATH="%s:$PATH"\n' "$BIN_DIR" "$BIN_DIR" >> "$RC"
        echo "Added $BIN_DIR to PATH in $RC"
      fi
    fi
    ;;
esac

echo "Installed: $BIN_DIR/redhawk"
echo "Open a new terminal, then run: redhawk"
