#!/usr/bin/env sh
# Package a prebuilt Kern binary for a Rust target triple (POSIX).
#
# Usage:
#   sh scripts/package-release.sh <target-triple> [out-dir]
#
# Expects the binary at target/<target-triple>/release/kern. Writes
# <out-dir>/kern-<target-triple>.tar.gz and a matching .sha256 file.
set -eu

TARGET="${1:?usage: package-release.sh <target-triple> [out-dir]}"
OUT_DIR="${2:-dist}"

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
case "$OUT_DIR" in
  /*) ;;
  *) OUT_DIR="$ROOT_DIR/$OUT_DIR" ;;
esac

BINARY="$ROOT_DIR/target/$TARGET/release/kern"
if [ ! -f "$BINARY" ]; then
  echo "error: binary not found at $BINARY (build with: cargo build --release -p kern-cli --target $TARGET)" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
STAGE_DIR=$(mktemp -d)
cleanup() { rm -rf "$STAGE_DIR"; }
trap cleanup EXIT INT TERM

cp "$BINARY" "$STAGE_DIR/kern"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/LICENSE"
cp "$ROOT_DIR/README.md" "$STAGE_DIR/README.md"
chmod +x "$STAGE_DIR/kern"

ASSET_NAME="kern-$TARGET.tar.gz"
ARCHIVE="$OUT_DIR/$ASSET_NAME"
rm -f "$ARCHIVE" "$ARCHIVE.sha256"
tar -czf "$ARCHIVE" -C "$STAGE_DIR" kern README.md LICENSE

if command -v sha256sum >/dev/null 2>&1; then
  DIGEST=$(sha256sum "$ARCHIVE" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
  DIGEST=$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')
else
  echo "error: need sha256sum or shasum to create checksums" >&2
  exit 1
fi
printf '%s  %s\n' "$DIGEST" "$ASSET_NAME" > "$ARCHIVE.sha256"
echo "Packaged $ARCHIVE ($DIGEST)"
