#!/bin/sh
# Проверка зависимостей: лицензии, уязвимости, дубликаты, источники.
#
# Правило без механизма не пишем (`docs/AGENTS.md` §5), поэтому здесь не совет,
# а скрипт с кодом возврата: краснота означает «зависимость не разрешена».
#
# Ставит `cargo-deny` один раз в $CARGO_HOME (в снапшот не попадает).
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if ! command -v cargo-deny >/dev/null 2>&1; then
    echo "deny: ставлю cargo-deny (один раз)"
    cargo install cargo-deny --locked --quiet
fi

echo "deny: конфиг"
cargo deny --all-features check 2>&1 | sed 's/^/  /'
echo "deny: ок"
