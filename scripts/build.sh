#!/usr/bin/env bash
set -euo pipefail

MODE="${1:-release}"

case "$MODE" in
    -h|--help)
        echo "Usage: $0 [release|debug]"
        echo ""
        echo "Build keymouse-monitor and assemble a self-contained dist/ folder."
        echo ""
        echo "Modes:"
        echo "  release  (default)  cargo build --release, profile = release"
        echo "  debug               cargo build (dev profile),   profile = debug"
        exit 0
        ;;
    release) FLAG="--release"; PROFILE="release" ;;
    debug)   FLAG="";         PROFILE="debug" ;;
    *)       echo "Usage: $0 [release|debug]" >&2; exit 1 ;;
esac

cargo build $FLAG

# Assemble a self-contained release folder: the exe (named monitor.exe so
# start.bat finds it) plus the frontend. The real build artifact stays in
# target/<profile>/; this just copies the deployable pieces into dist/.
mkdir -p dist
cp "target/$PROFILE/keymouse-monitor.exe" "dist/keymouse-monitor.exe"
cp "index.html" "dist/"
echo "✓ dist/monitor.exe"
echo "✓ dist/index.html"
