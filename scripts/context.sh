#!/usr/bin/env bash
# context.sh — сколько стоит старт: что агент прочитает ДО первой правки.
#
# Зачем: локальные агенты захлёбываются не на коде, а на чтении. Документы и
# карточки растут, и «прочитать всё» съедает контекст до того, как открыт первый
# файл кода. Скрипт меряет цену старта числами (строки, килобайты, оценка
# токенов) и показывает минимальный набор для конкретной карточки.
#
# Usage:
#   scripts/context.sh                  # цена старта: обязательное, карточки, справочники
#   scripts/context.sh --card tasks/<слаг>.md   # только разделы, нужные для работы
#   scripts/context.sh --why            # порядок чтения по INDEX.md
#
# Оценка токенов — chars/3 для русского текста; это порядок величины, а не счёт.

set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

PROCESS_LIMIT=150   # строк: процессный документ (AGENTS.md §5.7)
CARD_LIMIT=150      # строк: карточка в tasks/ (сторож в tn-tui/tests/docs.rs)
ROW_LIMIT=1200      # символов: строка захода в PLAN.md (там же)

# Считаем символы, а не байты: в пустой локали `wc -m` молча считает байты, и кириллица
# удорожает старт в полтора раза на бумаге. Оценка токенов — chars/3.
char_count() { LC_ALL=C.UTF-8 wc -m <"$1" | tr -d ' '; }

metrics() { # metrics <файл> → "строки<tab>КБ<tab>токены"
  local file="$1"
  [ -f "$file" ] || { printf '0\t0\t0\n'; return; }
  local lines kb chars
  lines=$(wc -l <"$file" | tr -d ' ')
  kb=$(( ($(wc -c <"$file") + 1023) / 1024 ))
  chars=$(char_count "$file")
  printf '%s\t%s\t%s\n' "$lines" "$kb" "$(( chars / 3 ))"
}

row() { # row <подпись> <файл> [метка]
  local label="$1" file="$2" note="${3:-}"
  local m lines kb tokens
  m=$(metrics "$file")
  IFS=$'\t' read -r lines kb tokens <<<"$m"
  printf '  %-46s %5s стр. %5s КБ  ~%6s ток.  %s\n' "$label" "$lines" "$kb" "$tokens" "$note"
}

if [ "${1:-}" = "--card" ]; then
  card="${2:-}"
  [ -f "$card" ] || { echo "нет такой карточки: $card" >&2; exit 2; }
  echo "Минимальный набор из $card — остальное читается только по вопросу:"
  echo
  toks=0
  # Разделы, которые нужны до кода: адреса, чего не трогать, приёмка/проверка.
  for section in "Адреса" "Чего не трогать" "Приёмка" "Проверка" "Проверка готовности" "Что осталось"; do
    body=$(awk -v want="$section" '
      /^#{2,3} / { inside = index($0, want) > 0; if (inside) { print $0; next } }
      inside { print }
    ' "$card")
    [ -z "$body" ] && continue
    chars=$(printf '%s' "$body" | LC_ALL=C.UTF-8 wc -m | tr -d ' ')
    toks=$(( toks + chars / 3 ))
    printf '%s\n\n' "$body"
  done
  echo "----"
  echo "Этих разделов: ~${toks} токенов. Целиком карточка: $(metrics "$card" | cut -f3) токенов."
  echo "Порядок: AGENTS.md §5 (правила) → docs/START.md (ходы) → эти разделы."
  exit 0
fi

if [ "${1:-}" = "--why" ]; then
  echo "Порядок чтения (docs/INDEX.md, «Порядок (три шага)»):"
  echo "  1. карточка в tasks/ — адреса, чего не трогать, приёмка:  scripts/context.sh --card <файл>"
  echo "  2. ОДИН раздел справочника по вопросу — не файл целиком"
  echo "  3. проверка:  scripts/check.sh   (шаги под таймером, docs/SANDBOX.md)"
  exit 0
fi

printf 'Обязательный старт (читается всегда):\n'
start=0
for f in AGENTS.md docs/START.md docs/SANDBOX.md; do
  row "$f" "$f"
  start=$(( start + $(metrics "$f" | cut -f3) ))
done
printf '  %-46s %5s %5s  ~%6s ток.\n' "итого обязательное" "" "" "$start"
echo

printf 'Таблица вех и последние заходы:\n'
row "docs/PLAN.md" "docs/PLAN.md"
plan_tokens=$(metrics docs/PLAN.md | cut -f3)
echo

printf 'Справочники — читаются ОДНИМ разделом, не целиком:\n'
for f in docs/HEADLESS.md docs/KEYS.md docs/INVARIANTS.md docs/GUI.md docs/UI.md \
         docs/ARCHITECTURE.md docs/FS-SAFETY.md docs/GAPS.md docs/UNDO.md docs/SMOKE.md \
         docs/PLAN-archive.md; do
  row "$f" "$f"
done
echo

printf 'Карточки в tasks/ (открытая — читается по разделам):\n'
for f in tasks/*.md; do
  [ -f "$f" ] || continue
  row "$f" "$f"
done
echo

echo "Нарушения пределов:"
bad=0
while IFS= read -r f; do
  [ -n "$f" ] || continue
  lines=$(wc -l <"$f" | tr -d ' ')
  if [ "$lines" -gt "$CARD_LIMIT" ]; then
    echo "  карточка $f: $lines строк (предел $CARD_LIMIT) — разбор в docs/GAPS.md"
    bad=$((bad + 1))
  fi
done < <(ls tasks/*.md 2>/dev/null)
for f in AGENTS.md docs/START.md docs/INDEX.md docs/PLAN.md docs/SKILLS.md docs/UNDO.md docs/PORT.md docs/PORT-BACKLOG.md docs/REFERENCES.md docs/SANDBOX.md; do
  [ -f "$f" ] || continue
  lines=$(wc -l <"$f" | tr -d ' ')
  if [ "$lines" -gt "$PROCESS_LIMIT" ]; then
    echo "  процессный документ $f: $lines строк (предел $PROCESS_LIMIT)"
    bad=$((bad + 1))
  fi
done
while IFS= read -r line; do
  chars=$(printf '%s' "$line" | LC_ALL=C.UTF-8 wc -m | tr -d ' ')
  if [ "$chars" -gt "$ROW_LIMIT" ]; then
    echo "  строка захода в docs/PLAN.md: $chars символов (предел $ROW_LIMIT)"
    bad=$((bad + 1))
  fi
done < <(grep -E '^\| \*\*Заход' docs/PLAN.md 2>/dev/null)
[ "$bad" -eq 0 ] && echo "  нет."
echo
echo "Цена старта без справочников и карточек: ~$(( start + plan_tokens )) токенов."
echo "Одна справка целиком (HEADLESS.md): $(metrics docs/HEADLESS.md | cut -f3) токенов — поэтому её читают разделом."
