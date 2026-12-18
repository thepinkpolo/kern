#!/usr/bin/env sh
# Build and install the KERNEL binary (POSIX sh).
#
# Usage:
#   ./scripts/install.sh [--prefix DIR] [--no-build]
#   ./scripts/install.sh --uninstall [--prefix DIR]
#
# This script only installs the `kernel` executable. Project data is created
# separately by `kernel init` inside each project.
set -eu

PREFIX="${KERNEL_INSTALL_DIR:-$HOME/.local/bin}"
DO_BUILD=1
UNINSTALL=0

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      [ $# -ge 2 ] || { echo "error: --prefix requires a directory" >&2; exit 2; }
      PREFIX="$2"; shift 2 ;;
    --no-build) DO_BUILD=0; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h|--help)
      sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
      exit 0 ;;
    *)
      echo "error: unknown argument: $1" >&2; exit 2 ;;
  esac
done

BIN_NAME="kernel"
TARGET="$PREFIX/$BIN_NAME"

if [ "$UNINSTALL" -eq 1 ]; then
  if [ -e "$TARGET" ]; then
    rm -f "$TARGET"
    echo "Removed $TARGET"
  else
    echo "Nothing to remove at $TARGET"
  fi
  echo "Note: project data lives in <project>/.kernel; run 'kernel uninstall' inside a project to remove it."
  exit 0
fi

if [ "$DO_BUILD" -eq 1 ]; then
  SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
  ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
  echo "Building KERNEL (release)..."
  (cd "$ROOT_DIR" && cargo build --release -p kernel-cli)
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
SOURCE="$ROOT_DIR/target/release/$BIN_NAME"
if [ ! -f "$SOURCE" ]; then
  echo "error: binary not found at $SOURCE (run without --no-build)" >&2
  exit 1
fi

mkdir -p "$PREFIX"
cp "$SOURCE" "$TARGET"
chmod +x "$TARGET"
echo "Installed KERNEL to $TARGET"
case ":$PATH:" in
  *":$PREFIX:"*) ;;
  *) echo "Note: $PREFIX is not on your PATH. Add it to use 'kernel' directly." ;;
esac
"$TARGET" --version || true
