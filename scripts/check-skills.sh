#!/bin/sh
# Навыки GPUI Kit должны соответствовать версии крейта в Cargo.lock.
#
# Зачем: агент читает навык вместо исходников фреймворка. Если крейт обновили,
# а навык нет — агент выучит устаревший API. Проверка дешёвая, запускать перед
# задачей про окно и перед сдачей захода.
#
# Запуск: scripts/check-skills.sh
set -u

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT" || exit 1

SKILLS=.agents/skills
MARKER="$SKILLS/.gpui-kit-version"

fail() {
    printf 'skills: %s\n' "$1" >&2
    exit 1
}

[ -f "$MARKER" ] || fail "нет $MARKER — запусти scripts/update-skills.sh"
[ -f "$SKILLS/gpui-kit/SKILL.md" ] || fail "нет gpui-kit/SKILL.md"
[ -f "$SKILLS/gpui-kit/references/coding-guides.md" ] || fail "нет coding-guides.md"
[ -f "$SKILLS/gpui-kit-design-guides/references/design-guides.md" ] || fail "нет design-guides.md"

want=$(sed -n 's/^gpui-kit=//p' "$MARKER" | sed -n '1p')
[ -n "$want" ] || fail "в $MARKER нет строки gpui-kit=..."

have=$(sed -n '/^name = "gpui-kit"$/{n;s/^version = "\(.*\)"$/\1/p;q;}' Cargo.lock)
[ -n "$have" ] || fail "в Cargo.lock нет пакета gpui-kit"

want_mm=$(printf '%s' "$want" | cut -d. -f1-2)
have_mm=$(printf '%s' "$have" | cut -d. -f1-2)
[ "$want_mm" = "$have_mm" ] || fail "навыки для $want, крейт $have — запусти scripts/update-skills.sh"

if grep -RIn --include=Cargo.toml -E '^[[:space:]]*gpui[[:space:]]*=' crates Cargo.toml >/dev/null 2>&1; then
    fail "прямая зависимость gpui в манифесте: нужен только gpui-kit"
fi

ref=$(sed -n 's/^ref=//p' "$MARKER" | sed -n '1p')
printf 'skills: ok — gpui-kit %s, ref %s\n' "$have" "${ref:-?}"
