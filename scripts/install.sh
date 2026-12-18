#!/usr/bin/env sh
# Install the Kern CLI without requiring Rust (prebuilt release binary).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.sh | sh
#   sh scripts/install.sh [--prefix DIR] [--version TAG|latest] [--base-url URL]
#   sh scripts/install.sh --from-source [--no-build] [--prefix DIR]
#   sh scripts/install.sh --uninstall [--prefix DIR]
#
# Default downloads the checksum-verified binary for Linux x86_64/aarch64 or
# macOS x86_64/arm64 from GitHub Releases. `--from-source` builds from a
# repository checkout and therefore requires Rust/Cargo.
# Project data lives in <project>/.kern and is managed by `kern init` /
# `kern uninstall`, never by this script.
set -eu

PREFIX="${KERN_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="latest"
BASE_URL=""
FROM_SOURCE=0
NO_BUILD=0
UNINSTALL=0

usage() {
  sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      [ $# -ge 2 ] || { echo "error: --prefix requires a directory" >&2; exit 2; }
      PREFIX="$2"; shift 2 ;;
    --version)
      [ $# -ge 2 ] || { echo "error: --version requires a tag (e.g. v0.1.0)" >&2; exit 2; }
      VERSION="$2"; shift 2 ;;
    --base-url)
      [ $# -ge 2 ] || { echo "error: --base-url requires a URL" >&2; exit 2; }
      BASE_URL="$2"; shift 2 ;;
    --from-source) FROM_SOURCE=1; shift ;;
    --no-build) NO_BUILD=1; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "error: unknown argument: $1" >&2; exit 2 ;;
  esac
done

TARGET_BIN="$PREFIX/kern"

if [ "$UNINSTALL" -eq 1 ]; then
  if [ -f "$TARGET_BIN" ]; then
    rm -f "$TARGET_BIN"
    echo "Removed $TARGET_BIN"
  else
    echo "Nothing to remove at $TARGET_BIN"
  fi
  echo "Note: project data lives in <project>/.kern; run 'kern uninstall' inside a project to remove it."
  exit 0
fi

if [ "$FROM_SOURCE" -eq 1 ]; then
  SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" 2>/dev/null && pwd || true)
  if [ -z "$SCRIPT_DIR" ] || [ ! -f "$SCRIPT_DIR/../Cargo.toml" ]; then
    echo "error: --from-source must be run from a repository checkout (./scripts/install.sh --from-source)" >&2
    exit 1
  fi
  ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
  if [ "$NO_BUILD" -eq 0 ]; then
    echo "Building Kern from source (requires Rust)..."
    (cd "$ROOT_DIR" && cargo build --release -p kern-cli)
  fi
  SOURCE="$ROOT_DIR/target/release/kern"
  if [ ! -f "$SOURCE" ]; then
    echo "error: release binary not found at $SOURCE (run without --no-build)" >&2
    exit 1
  fi
  mkdir -p "$PREFIX"
  cp "$SOURCE" "$TARGET_BIN"
  chmod +x "$TARGET_BIN"
  echo "Installed Kern to $TARGET_BIN"
else
  OS=$(uname -s 2>/dev/null || echo unknown)
  ARCH=$(uname -m 2>/dev/null || echo unknown)
  case "$OS:$ARCH" in
    Linux:x86_64|Linux:amd64) TARGET="x86_64-unknown-linux-gnu" ;;
    Linux:aarch64|Linux:arm64) TARGET="aarch64-unknown-linux-gnu" ;;
    Darwin:x86_64) TARGET="x86_64-apple-darwin" ;;
    Darwin:arm64|Darwin:aarch64) TARGET="aarch64-apple-darwin" ;;
    *)
      echo "error: no prebuilt binary for $OS/$ARCH. Supported: Linux x86_64/aarch64, macOS x86_64/arm64." >&2
      echo "       Build from source with: ./scripts/install.sh --from-source" >&2
      exit 1 ;;
  esac

  if [ -z "$BASE_URL" ]; then
    if [ "$VERSION" = "latest" ]; then
      BASE_URL="https://github.com/thepinkpolo/kern/releases/latest/download"
    else
      BASE_URL="https://github.com/thepinkpolo/kern/releases/download/$VERSION"
    fi
  fi
  BASE_URL="${BASE_URL%/}"
  ASSET="kern-$TARGET.tar.gz"

  download() {
    url="$1"; out="$2"
    if command -v curl >/dev/null 2>&1; then
      curl -fsSL --retry 3 "$url" -o "$out"
    elif command -v wget >/dev/null 2>&1; then
      wget -q -O "$out" "$url"
    else
      echo "error: curl or wget is required to download $url" >&2
      exit 1
    fi
  }

  TMP_DIR=$(mktemp -d 2>/dev/null || mktemp -d -t kern-install)
  cleanup() { rm -rf "$TMP_DIR"; }
  trap cleanup EXIT INT TERM

  echo "Downloading $ASSET ($VERSION)..."
  download "$BASE_URL/$ASSET" "$TMP_DIR/$ASSET"
  download "$BASE_URL/$ASSET.sha256" "$TMP_DIR/$ASSET.sha256"
  EXPECTED=$(awk '{print $1}' "$TMP_DIR/$ASSET.sha256")
  if [ -z "$EXPECTED" ]; then
    echo "error: checksum file $ASSET.sha256 is empty or malformed" >&2
    exit 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL=$(sha256sum "$TMP_DIR/$ASSET" | awk '{print $1}')
  elif command -v shasum >/dev/null 2>&1; then
    ACTUAL=$(shasum -a 256 "$TMP_DIR/$ASSET" | awk '{print $1}')
  else
    echo "error: need sha256sum or shasum to verify the download" >&2
    exit 1
  fi
  if [ "$(printf '%s' "$EXPECTED" | tr 'A-F' 'a-f')" != "$(printf '%s' "$ACTUAL" | tr 'A-F' 'a-f')" ]; then
    echo "error: checksum mismatch for $ASSET (expected $EXPECTED, got $ACTUAL)" >&2
    exit 1
  fi
  mkdir -p "$TMP_DIR/unpack"
  tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR/unpack"
  if [ ! -f "$TMP_DIR/unpack/kern" ]; then
    echo "error: archive $ASSET did not contain the kern binary" >&2
    exit 1
  fi
  mkdir -p "$PREFIX"
  cp "$TMP_DIR/unpack/kern" "$TARGET_BIN"
  chmod +x "$TARGET_BIN"
  echo "Installed Kern to $TARGET_BIN"
fi

case ":$PATH:" in
  *":$PREFIX:"*) ;;
  *) echo "Note: $PREFIX is not on your PATH. Add it to use 'kern' directly." ;;
esac
"$TARGET_BIN" --version || true
