#!/usr/bin/env bash
# scope.sh — механическая проверка «не трогал того, чего не касался».
#
# Карточка (`tasks/<слаг>.md`) объявляет адреса: файлы, которые задаче разрешено
# менять. Скрипт берёт текущий дифф и говорит, есть ли в нём файлы
# вне объявленного. Выход 1 — агент вышел за границы карточки.
#
# Без этого правила «Чего не трогать» в карточке — просто текст, который
# вежливый агент вежливо игнорирует: полный прогон тестов падает на постороннем
# тесте, и агент идёт «чинить» чужой код.
#
# Usage:
#   scripts/scope.sh tasks/undo.md                # сверить дифф с карточкой
#   scripts/scope.sh tasks/undo.md --allow docs/PLAN.md
#   scripts/scope.sh --list tasks/undo.md         # что карточка разрешает
#   scripts/scope.sh --self                        # только объём диффа, без карточки
#
# Отдельно краснеет тест: файл `*/tests/*` (и `*/tests.rs`), которого карточка не
# называет поимённо. Правило — AGENTS.md §5.9: тест, поправленный «чтобы прошло»,
# это ложь в отчёте, и вежливый агент делает это первым делом.
#
# Дифф считается как: рабочее дерево против HEAD + неотслеживаемые файлы.

set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

CARD=""
ALLOW=()
LIST_ONLY=0
SELF_ONLY=0

while [ $# -gt 0 ]; do
  case "$1" in
    --allow) ALLOW+=("$2"); shift 2 ;;
    --list)  LIST_ONLY=1; CARD="${2:-}"; shift 2 ;;
    --self)  SELF_ONLY=1; shift ;;
    -h|--help) sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) CARD="$1"; shift ;;
  esac
done

changed() {
  { git diff --name-only HEAD 2>/dev/null
    git ls-files --others --exclude-standard 2>/dev/null
  } | sort -u
}

# Пути из карточки: всё в бэктиках, что похоже на путь, обрезаем до файла или каталога.
#   `crates/tn-core/src/pane.rs:1030-1110` → crates/tn-core/src/pane.rs
#   `crates/tn-shell/src/lib.rs::Shell`    → crates/tn-shell/src/lib.rs
#   `crates/...`                           → crates/   (каталог: разрешено внутри)
#
# Читаются только разделы «Адреса» и «Доки»: путь, названный в «Чего не трогать», —
# это ровно то, что менять нельзя, и он не должен попадать в разрешения.
allowed_from_card() {
  local card="$1"
  [ -f "$card" ] || { echo "нет карточки: $card" >&2; return 1; }
  awk '/^## (Адреса|Доки)/ { on = 1; next } /^## / { on = 0 } on' "$card" \
    | grep -o '`[^`]*`' \
    | tr -d '`' \
    | grep -E '^(crates|docs|scripts|src|tests)/|^AGENTS\.md$|^Cargo\.(toml|lock)$|^README\.md$|^deny\.toml$' \
    | sed -E 's#[`].*##; s#::.*##; s#:[0-9]+(-[0-9]+)?$##; s#[[:space:]]+[—–-][[:space:]].*##' \
    | sort -u
}

# ---- только объём ---------------------------------------------------------
if [ "$SELF_ONLY" = 1 ]; then
  FILES=$(changed)
  N=$(printf '%s\n' "$FILES" | grep -c . || true)
  if [ "$N" -eq 0 ]; then echo "дифф пуст"; exit 0; fi
  echo "$FILES"
  LINES=$(git diff --numstat HEAD 2>/dev/null | awk '{a+=$1; d+=$2} END {printf "%d+/%d-", a, d}')
  printf '\nфайлов: %s, строк: %s\n' "$N" "$LINES"
  [ "$N" -gt 12 ] && { echo "Больше 12 файлов — это уже не одна задача: проверь карточку."; exit 1; }
  exit 0
fi

# ---- сверка с карточкой ---------------------------------------------------
[ -n "$CARD" ] || { echo "нужна карточка: scripts/scope.sh tasks/<слаг>.md" >&2; exit 2; }
# Сама карточка — часть задачи: её правят вперёд (адреса), и она же в диффе.
CARD_ADDRS=$(allowed_from_card "$CARD" || true)
if [ -z "$CARD_ADDRS" ]; then
  echo "в карточке нет адресов — задача агенту не выдаётся (AGENTS.md §3)" >&2
  exit 1
fi
ALLOWED=$(printf '%s\n%s\n' "$CARD" "$CARD_ADDRS" | sort -u)

if [ "$LIST_ONLY" = 1 ]; then
  echo "Карточка разрешает:"
  printf '  %s\n' $ALLOWED
  exit 0
fi

# Файл разрешён, если совпал точно или лежит внутри разрешённого каталога.
is_allowed() {
  local f="$1" a p
  for a in $ALLOWED "${ALLOW[@]:-}"; do
    [ -z "$a" ] && continue
    [ "$f" = "$a" ] && return 0
    # `crates/` — это каталог: шаблон строится без второго слэша (`crates//*` не совпадал).
    p="${a%/}"
    case "$f" in "$p"/*) return 0 ;; esac
    # карточка сама и обновление плана — часть задачи
    case "$a" in docs/tasks/*|tasks/*) [ "$f" = "$a" ] && return 0 ;; esac
  done
  return 1
}

# Тест — это контракт (AGENTS.md §5.9): каталог карточки его не разрешает, только имя файла.
is_test_file() {
  case "$1" in
    */tests/*|tests/*|*/tests.rs|tests.rs|*_test.rs) return 0 ;;
  esac
  return 1
}

# Назван ли файл в карточке (или в --allow) ровно этим путём, а не каталогом.
named_exactly() {
  local f="$1" a
  for a in $CARD_ADDRS "${ALLOW[@]:-}"; do
    [ -z "$a" ] && continue
    [ "$f" = "$a" ] && return 0
  done
  return 1
}

OFFENDERS=""
TEST_OFFENDERS=""
TOTAL=0
while read -r f; do
  [ -z "$f" ] && continue
  TOTAL=$((TOTAL + 1))
  # Тест проверяем первым: он краснеет даже там, где карточка разрешила весь каталог.
  if is_test_file "$f" && ! named_exactly "$f"; then
    TEST_OFFENDERS="$TEST_OFFENDERS$f"$'\n'
  elif ! is_allowed "$f"; then
    OFFENDERS="$OFFENDERS$f"$'\n'
  fi
done < <(changed)

if [ "$TOTAL" -eq 0 ]; then
  echo "Дифф пуст — нечего сверять."
  exit 0
fi

if [ -n "$TEST_OFFENDERS" ]; then
  echo "Тронуты тесты, которых карточка не называет (AGENTS.md §5.9):"
  printf '%s' "$TEST_OFFENDERS" | sed 's/^/  ✗ /'
  echo "Тест — контракт: красный тест это факт о коде. Если контракт правда меняется,"
  echo "впиши файл теста в адреса карточки и напиши в отчёте, ЧТО за контракт изменился."
  echo
fi

if [ -n "$OFFENDERS" ] || [ -n "$TEST_OFFENDERS" ]; then
  if [ -n "$OFFENDERS" ]; then
  echo "Вне карточки изменено:"
  printf '%s' "$OFFENDERS" | sed 's/^/  ✗ /'
  echo
  echo "Карточка: $CARD"
  echo "Разрешено карточкой:"
  printf '%s\n' $ALLOWED | sed 's/^/  · /'
  echo
  echo "Что делать: либо это правка не по задаче (откатить: git checkout -- <файл>),"
  echo "либо она нужна — тогда адрес вписывается в карточку до работы, а не после."
  fi
  exit 1
fi

echo "ok: все $TOTAL изменённых файлов внутри карточки $CARD"
