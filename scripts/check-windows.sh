#!/usr/bin/env bash
# check-windows.sh — проверка того, что код собирается под Windows, не имея Windows.
#
# Зачем: «не собирается на винде» — это ошибка, которую дешевле поймать здесь, чем у человека.
# `cargo check` под чужую цель проверяет весь код, включая `#[cfg(windows)]`-ветки и все тестовые
# цели: типы, импорты, `std::os::unix` без `#[cfg]`. Линковки и запуска тут нет — для них нужен
# MSVC-линкер или сама Windows; об этом скрипт говорит прямо, а не выдаёт проверку типов за сборку.
#
# Что нужно: `rustup target add x86_64-pc-windows-msvc` (один раз, ~20 МБ).
#
# Usage:
#   scripts/check-windows.sh            # воркспейс без окна и без tn-app
#   scripts/check-windows.sh --with-app # вместе с tn-app (окно всё равно не собирается)
#
# Код возврата: 0 — код под Windows собирается; 1 — нет; 3 — цель не установлена.

set -u

cd "$(dirname "$0")/.." || exit 1

TARGET=x86_64-pc-windows-msvc
LOG="${TN_WINDOWS_LOG:-$(mktemp -t tn-windows-XXXXXX.log)}"

if ! command -v rustup >/dev/null 2>&1; then
    echo "check-windows: нужен rustup — им ставится цель $TARGET" >&2
    exit 3
fi

if ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
    echo "check-windows: цели $TARGET нет. Поставить: rustup target add $TARGET" >&2
    exit 3
fi

EXCLUDE=(--exclude tn-gui-tests)
if [ "${1:-}" != "--with-app" ]; then
    EXCLUDE+=(--exclude tn-app)
fi

echo "check-windows: cargo check --target $TARGET --all-targets (лог: $LOG)"
if cargo check --locked --target "$TARGET" --workspace "${EXCLUDE[@]}" --all-targets \
        >"$LOG" 2>&1; then
    echo "check-windows: ok — код и тестовые цели под Windows собираются"
    echo "check-windows: линковка и запуск этой проверкой не покрыты: для них нужна Windows"
    exit 0
fi

echo "check-windows: КРАСНО — ошибки под Windows:" >&2
grep -E "^(error|warning: unused)" -A 6 "$LOG" | head -60 >&2
echo "check-windows: полный лог: $LOG" >&2
exit 1
