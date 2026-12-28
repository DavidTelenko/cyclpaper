#!/usr/bin/env bash
set -euo pipefail

# Build and install the KDE Plasma 6 Cycle Paper wallpaper plugin.
#
# Usage:
#   ./install.sh                  # System QML plugin install (may prompt for sudo) + user Plasma package
#   ./install.sh --user           # Install both QML plugin (~/.local/lib/qt6/qml) and Plasma package to $HOME
#   ./install.sh --qml-dir <DIR>  # Override Qt6 QML plugin install directory

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
BUILD_DIR="${SCRIPT_DIR}/build"
PACKAGE_DIR="${SCRIPT_DIR}/package"

USER_ONLY=0
QML_DIR=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --user)
            USER_ONLY=1
            shift
            ;;
        --qml-dir)
            QML_DIR="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '3,9p' "$0"
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 1
            ;;
    esac
done

echo "==> Building cyclpaper-kde Rust library (release)..."
cargo build --release -p cyclpaper-kde --manifest-path "${REPO_ROOT}/Cargo.toml"

CMAKE_ARGS=(
    -S "${SCRIPT_DIR}"
    -B "${BUILD_DIR}"
    -DCMAKE_BUILD_TYPE=Release
    -DCYCLPAPER_RUST_TARGET_DIR="${REPO_ROOT}/target/release"
)

if [[ -n "${QML_DIR}" ]]; then
    CMAKE_ARGS+=(-DKDE_INSTALL_QMLDIR="${QML_DIR}")
elif [[ "${USER_ONLY}" -eq 1 ]]; then
    QML_DIR="${HOME}/.local/lib/qt6/qml"
    CMAKE_ARGS+=(-DKDE_INSTALL_QMLDIR="${QML_DIR}")
fi

echo "==> Configuring and building Qt6/QML plugin..."
cmake "${CMAKE_ARGS[@]}"
cmake --build "${BUILD_DIR}" --parallel

echo "==> Installing Qt6/QML plugin..."
if [[ "${USER_ONLY}" -eq 1 ]] || [[ -n "${QML_DIR}" && -w "$(dirname "${QML_DIR}")" ]]; then
    cmake --install "${BUILD_DIR}"
else
    sudo cmake --install "${BUILD_DIR}"
fi

echo "==> Installing Plasma 6 wallpaper package (org.cyclpaper.wallpaper)..."
if kpackagetool6 --type Plasma/Wallpaper --show org.cyclpaper.wallpaper >/dev/null 2>&1; then
    kpackagetool6 --type Plasma/Wallpaper --upgrade "${PACKAGE_DIR}"
else
    kpackagetool6 --type Plasma/Wallpaper --install "${PACKAGE_DIR}"
fi

echo
echo "Installed Cycle Paper Plasma 6 wallpaper plugin."
if [[ "${USER_ONLY}" -eq 1 ]]; then
    echo "NOTE: Because you used --user, ensure Plasma sees your user QML import path by adding:"
    echo "  QML_IMPORT_PATH=${QML_DIR}"
    echo "to ~/.config/environment.d/cyclpaper.conf and restarting your Plasma session."
else
    echo "Restart plasmashell (e.g. 'systemctl --user restart plasma-plasmashell') and select"
    echo "'Cycle Paper' under Desktop and Wallpaper settings."
fi
