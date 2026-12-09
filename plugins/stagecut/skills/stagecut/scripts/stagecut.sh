#!/usr/bin/env sh
set -eu

if [ -n "${STAGECUT_BIN:-}" ] && [ -x "$STAGECUT_BIN" ]; then
  exec "$STAGECUT_BIN" "$@"
fi

if command -v stagecut >/dev/null 2>&1; then
  exec stagecut "$@"
fi

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/../../../../.." && pwd)"

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS" in
  Darwin) OS_TAG="macos" ;;
  Linux) OS_TAG="linux" ;;
  *) echo "stagecut.sh: unsupported OS '$OS' (use stagecut.cmd on Windows)" >&2; exit 1 ;;
esac
case "$ARCH" in
  x86_64|amd64) ARCH_TAG="x64" ;;
  arm64|aarch64) ARCH_TAG="arm64" ;;
  *) echo "stagecut.sh: unsupported architecture '$ARCH'" >&2; exit 1 ;;
esac

for candidate in \
  "$REPO_ROOT/runtime/stagecut-${OS_TAG}-${ARCH_TAG}/stagecut" \
  "$REPO_ROOT/target/release/stagecut" \
  "$HOME/.local/bin/stagecut"
do
  if [ -x "$candidate" ]; then
    exec "$candidate" "$@"
  fi
done

echo "stagecut binary not found. Install from https://github.com/dcc-mcp/stagecut/releases or set STAGECUT_BIN." >&2
exit 127
