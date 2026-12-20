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

# RedHawk Phish (evilginx2 fork): optional, needs Go and a C compiler.
PHISH_DIR="../phish"
if [ -d "$PHISH_DIR" ] && command -v go >/dev/null 2>&1 && command -v "${CC:-cc}" >/dev/null 2>&1; then
  if (cd "$PHISH_DIR" && ./build.sh); then
    install -m 755 "$PHISH_DIR/build/redhawk-phish" "$BIN_DIR/redhawk-phish"
    DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/redhawk-phish"
    mkdir -p "$DATA_DIR"
    cp -R "$PHISH_DIR/phishlets" "$DATA_DIR/"
    cp -R "$PHISH_DIR/redirectors" "$DATA_DIR/"
    echo "Installed: $BIN_DIR/redhawk-phish"
  else
    echo "Skipping redhawk-phish (build failed)" >&2
  fi
else
  echo "Skipping redhawk-phish (needs go and a C compiler)"
fi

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
