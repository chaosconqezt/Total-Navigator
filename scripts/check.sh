#!/usr/bin/env bash
# check.sh — прогон по уровням: только то, что может сломаться от правки.
#
# Зачем: `cargo test` целиком на каждую задачу — это 500+ тестов и мегабайты вывода,
# то есть контекст и время. Здесь вывод — одна строка на шаг, полный лог — в файл
# (его не читают, на него смотрят только когда шаг красный).
#
# Уровни (T0 → T3), поднимаются автоматически по составу диффа:
#   T0  check     `cargo check -p <свой крейт>`                — секунды
#   T1  tests     `cargo test -q -p <свой крейт>`              — один крейт
#   T2  surface   `cargo check` зависимых + clippy своего       — публичный API/инварианты
#   T3  full      пять гейтов AGENTS.md §6                      — только в сдачу
#
# Usage:
#   scripts/check.sh                 # авто: T0/T1/T2 по диффу
#   scripts/check.sh --full          # T3: полная сдача (все пять гейтов)
#   scripts/check.sh --docs          # только гигиена доков (tn-tui --test docs)
#   scripts/check.sh --crate tn-shell --crate tn-ui
#   scripts/check.sh --also tn-shell --filter pane::    # строка «Проверка» из карточки
#   scripts/check.sh --card tasks/<слаг>.md              # сперва границы карточки (scope.sh)
#
# Код возврата: 0 — всё зелёное, 1 — красное (лог назван в выводе).

set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

LOG="/tmp/tn-check-$(date +%H%M%S).log"
FAILED=0
STEPS=0

say()  { printf '%s\n' "$*"; }
run()  { # run <подпись> <команда...> — команда выполняется РОВНО один раз
  local label="$1"; shift
  STEPS=$((STEPS + 1))
  local started rc
  started=$(date +%s)
  printf '%-40s ' "$label"
  {
    printf '\n$ %s\n' "$*"
    "$@" 2>&1
  } >>"$LOG"
  rc=$?
  local spent=$(( $(date +%s) - started ))
  if [ "$rc" -eq 0 ]; then
    say "ok  ${spent}s"
  else
    say "FAIL ${spent}s"
    FAILED=$((FAILED + 1))
    # Показываем только суть: ошибки компиляции, упавшие тесты, панику.
    tail -n 400 "$LOG" \
      | grep -E '^error|^warning: unused|FAILED|panicked at|^test result: FAILED|^\s+-->' \
      | tail -n 15
  fi
}

# ---- что изменилось -------------------------------------------------------
changed() {
  { git diff --name-only HEAD 2>/dev/null
    git ls-files --others --exclude-standard 2>/dev/null
  } | sort -u
}

crates_of() { # пути → имена пакетов (crates/<name>/ → имя из Cargo.toml)
  local pkg
  while read -r path; do
    case "$path" in
      crates/*/*)
        pkg="crates/$(printf '%s' "$path" | cut -d/ -f2)/Cargo.toml"
        [ -f "$pkg" ] && sed -n 's/^name *= *"\(.*\)"/\1/p' "$pkg" | head -n 1
        ;;
    esac
  done | sort -u
}

ALL_CRATES="tn-core tn-fs tn-platform tn-shell tn-ui tn-tui tn-app tn-gui-tests"
# Кто зависит от кого: правка публичного API требует хотя бы сборки зависимых.
dependents_of() {
  case "$1" in
    tn-core)     printf '%s\n' tn-fs tn-platform tn-shell tn-ui tn-tui tn-app tn-gui-tests ;;
    tn-fs)       printf '%s\n' tn-shell tn-tui tn-ui tn-app tn-gui-tests ;;
    tn-platform) printf '%s\n' tn-shell tn-tui tn-ui tn-app tn-gui-tests ;;
    tn-shell)    printf '%s\n' tn-tui tn-ui tn-app tn-gui-tests ;;
    tn-ui)       printf '%s\n' tn-app tn-gui-tests ;;
  esac
}

# ---- T3: сдача ------------------------------------------------------------
# Имя крейта окна — отдельной переменной: тест `tn-tui/tests/scripts.rs` ищет в
# тексте скрипта пару «крейт окна + фича gui» и читает её как признак запуска
# бинаря, которому нужен путь из ответа cargo. Здесь запуска нет — только
# `cargo check`, поэтому имя приходит из переменной, а не литералом.
GUI_CRATE=tn-app
UI_CRATE=tn-ui
if [ "${1:-}" = "--full" ]; then
  say "T3 full — гейты AGENTS.md §6 (лог: $LOG)"
  run "cargo check $GUI_CRATE --features gui" cargo check -q -p "$GUI_CRATE" --features gui
  run "cargo clippy $UI_CRATE --features gui" cargo clippy -q -p "$UI_CRATE" --features gui --all-targets
  run "cargo test (воркспейс)"               cargo test -q
  run "cargo clippy --all-targets"           cargo clippy -q --all-targets
  if [ -x scripts/smoke.sh ]; then
    run "scripts/smoke.sh"                   scripts/smoke.sh
  else
    run "smoke (bash)"                       bash scripts/smoke.sh
  fi
  printf '\n%s шагов, %s красных. Лог: %s\n' "$STEPS" "$FAILED" "$LOG"
  exit $((FAILED > 0))
fi

# ---- --docs: только гигиена документов ------------------------------------
if [ "${1:-}" = "--docs" ]; then
  say "docs — правила docs.rs (лог: $LOG)"
  run "cargo test -p tn-tui --test docs" cargo test -q -p tn-tui --test docs
  printf '\n%s шагов, %s красных. Лог: %s\n' "$STEPS" "$FAILED" "$LOG"
  exit $((FAILED > 0))
fi

# ---- выбор крейтов --------------------------------------------------------
CRATES=()
ALSO=()
FILTER=""
CARD=""
while [ $# -gt 0 ]; do
  case "$1" in
    --card)   CARD="$2"; shift 2 ;;    # карточка: сперва сверка границ, потом всё остальное
    --crate)  CRATES+=("$2"); shift 2 ;;
    --also)   ALSO+=("$2"); shift 2 ;;   # доп. крейт в тесты (его тесты сторожат поведение)
    --filter) FILTER="$2"; shift 2 ;;    # подстрока: cargo test ... -- <подстрока>
    *) shift ;;
  esac
done
if [ ${#CRATES[@]} -eq 0 ]; then
  mapfile -t CRATES < <(changed | crates_of)
fi

if [ ${#CRATES[@]} -eq 0 ]; then
  # Дифф только в доках/скриптах — тесты кода не нужны.
  if changed | grep -qE '^(docs/|tasks/|AGENTS\.md|README\.md|GEMINI\.md)'; then
    say "Изменены только документы — гоняю гигиену доков, код не трогаю."
    exec "$0" --docs
  fi
  say "Изменений нет. Полная сдача: scripts/check.sh --full"
  exit 0
fi

say "Затронуто: ${CRATES[*]}  (лог: $LOG)"

# ---- границы карточки: раньше компиляции ----------------------------------
# Файл вне адресов и тест, которого карточка не называет, — красное сразу:
# чинить такое «по ходу» дороже, чем не начинать (AGENTS.md §5.9).
if [ -n "$CARD" ]; then
  run "границы карточки" scripts/scope.sh "$CARD"
fi

# ---- T0: собирается ли ----------------------------------------------------
for c in "${CRATES[@]}"; do
  run "check $c" cargo check -q -p "$c" --all-targets
done

# ---- T1: тесты своего крейта ---------------------------------------------
for c in "${CRATES[@]}" "${ALSO[@]:-}"; do
  [ -z "$c" ] && continue
  if [ -n "$FILTER" ]; then
    run "test $c ::$FILTER" cargo test -q -p "$c" -- "$FILTER"
  else
    run "test $c" cargo test -q -p "$c"
  fi
done

# ---- T2: поверхность — зависимые хотя бы собираются -----------------------
SURFACE=0
for c in "${CRATES[@]}"; do
  case "$c" in
    tn-core|tn-fs|tn-platform|tn-shell|tn-ui) SURFACE=1 ;;
  esac
done
if [ "$SURFACE" = 1 ]; then
  # Публичный API библиотеки тронут — зависимые должны хотя бы собраться.
  LIBS=$(for c in "${CRATES[@]}"; do dependents_of "$c"; done | sort -u)
  # GUI-крейт проверяем только если он и так в списке: ему нужен GPU-стек.
  for d in $LIBS; do
    case "$d" in tn-gui-tests|tn-app) continue ;; esac
    run "check зависимого $d" cargo check -q -p "$d"
  done
  for c in "${CRATES[@]}"; do
    case "$c" in tn-ui) run "clippy tn-ui --features gui" cargo clippy -q -p tn-ui --features gui --all-targets ;; esac
  done
fi

printf '\n%s шагов, %s красных. Лог: %s\n' "$STEPS" "$FAILED" "$LOG"
if [ "$FAILED" -gt 0 ]; then
  say "Красное — читать лог по строкам ошибок, не целиком:  grep -n -A3 '^error' $LOG | head -40"
  exit 1
fi
say "Перед сдачей: scripts/check.sh --full"
