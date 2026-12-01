#!/usr/bin/env bash
# Собрать и запустить окно одной командой. Не хитрее, чем нужно: проверяем то,
# о что спотыкается человек после первого `cargo run` на Linux.
#
# Два правила, из-за которых скрипт и переписан:
#   1. путь к бинарю берётся из ответа cargo, а не угадывается как `./target/…`:
#      при CARGO_TARGET_DIR или `--target-dir` бинарь лежит не там;
#   2. подсказка про пакеты — для вашего дистрибутива (`pacman`, не `apt`).
#
# Использование: scripts/run-gui.sh [каталог]     TN_DISTRO=arch — если автоопределение врёт.
set -u

PATH_ARG="${1:-$PWD}"
cd "$(dirname "$0")/.." || exit 2

DISTRO="${TN_DISTRO:-}"
if [ -z "$DISTRO" ] && [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    . /etc/os-release
    case " ${ID:-} ${ID_LIKE:-} " in
        *arch* | *manjaro*) DISTRO=arch ;;
        *fedora* | *rhel* | *centos*) DISTRO=fedora ;;
        *suse* | *opensuse*) DISTRO=suse ;;
        *) DISTRO=debian ;;
    esac
fi
DISTRO="${DISTRO:-debian}"

if [ "$(uname -s)" = "Linux" ]; then
    MISSING=""
    pkg-config --exists xkbcommon 2>/dev/null || MISSING="$MISSING xkbcommon"
    pkg-config --exists xkbcommon-x11 2>/dev/null || MISSING="$MISSING xkbcommon-x11"
    pkg-config --exists wayland-client 2>/dev/null || MISSING="$MISSING wayland-client"
    # fontconfig тянет yeslogic-fontconfig-sys: без .pc падает его build.rs.
    pkg-config --exists fontconfig 2>/dev/null || MISSING="$MISSING fontconfig"
    if [ -n "$MISSING" ]; then
        echo "не хватает системных пакетов:$MISSING" >&2
        echo "поставить их (дистрибутив: $DISTRO):" >&2
        case "$DISTRO" in
            arch)
                echo "  sudo pacman -S pkgconf fontconfig libxkbcommon wayland libxcb libx11 vulkan-icd-loader mesa" >&2
                ;;
            fedora)
                echo "  sudo dnf install pkgconf-pkg-config fontconfig-devel libxkbcommon-devel libxkbcommon-x11-devel \\" >&2
                echo "      wayland-devel libX11-devel libxcb-devel vulkan-loader mesa-vulkan-drivers" >&2
                ;;
            suse)
                echo "  sudo zypper install pkg-config fontconfig-devel libxkbcommon-devel libxkbcommon-x11-devel \\" >&2
                echo "      wayland-devel libX11-devel libxcb-devel libvulkan1 Mesa-libvulkan1" >&2
                ;;
            *)
                echo "  sudo apt-get install -y pkg-config libfontconfig1-dev \\" >&2
                echo "      libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \\" >&2
                echo "      libx11-dev libx11-xcb-dev libxcb1-dev libvulkan1 mesa-vulkan-drivers" >&2
                ;;
        esac
        exit 2
    fi
fi

echo "собираю окно (первый раз это долго)…"
# `json-render-diagnostics`: ошибки сборки идут человеческими в stderr, путь к
# бинарю — в stdout. Человека не приходится кормить JSON-ом ради одной строки.
BIN_PATH="$(CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
    cargo build -p tn-app --features gui --message-format=json-render-diagnostics \
    | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | grep -E '/tn$' | tail -1)"
if [ -z "$BIN_PATH" ] || [ ! -x "$BIN_PATH" ]; then
    echo "сборка не дала бинаря — смотрите вывод cargo выше" >&2
    exit 1
fi

echo "запускаю $BIN_PATH на $PATH_ARG"
exec "$BIN_PATH" "$PATH_ARG"
