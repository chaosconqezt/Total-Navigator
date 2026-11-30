#!/bin/sh
# Один заход по всему поведению, которое видно без окна.
#
# Смысл: проверить менеджер целиком за один запуск, а не вспоминать команды.
# Каждая проверка — сценарий протокола (`docs/HEADLESS.md`), то есть тот же путь,
# которым ходит окно. Что проверить руками в окне — `docs/SMOKE.md`.
#
# Запуск:  scripts/smoke.sh          (тихо: только итог и провалы)
#          scripts/smoke.sh -v       (печатать каждый ответ протокола)
set -u

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT" || exit 1

VERBOSE=0
[ "${1:-}" = "-v" ] && VERBOSE=1

FX=$(mktemp -d "${TMPDIR:-/tmp}/tn-smoke.XXXXXX") || exit 1
cleanup() { rm -rf "$FX"; }
trap cleanup EXIT INT TERM

# Сценарии не делят состояние: у каждой группы свой каталог, иначе одна проверка
# меняет фикстуру другой — и провал показывает не поведение, а порядок проверок.
LEFT=""
RIGHT=""
fresh() {
    LEFT="$FX/$1/left"
    RIGHT="$FX/$1/right"
    mkdir -p "$LEFT/sub" "$LEFT/weight" "$RIGHT"
    : >"$LEFT/apple.txt"
    : >"$LEFT/banana.txt"
    : >"$LEFT/.hidden.txt"
    head -c 5000 /dev/zero >"$LEFT/weight/f.bin"
}

PASS=0
FAIL=0

tn() {
    printf '%s' "$1" | "$BIN" --left "$LEFT" --right "$RIGHT" 2>&1
}

# expect <название> <подстрока> <вывод>
expect() {
    name=$1
    needle=$2
    haystack=$3
    [ "$VERBOSE" = 1 ] && printf '%s\n' "$haystack" | sed 's/^/    | /'
    if printf '%s' "$haystack" | grep -qF -- "$needle"; then
        PASS=$((PASS + 1))
        printf '  ок    %s\n' "$name"
    else
        FAIL=$((FAIL + 1))
        printf '  ФЕЙЛ  %s — нет «%s»\n' "$name" "$needle"
        printf '%s\n' "$haystack" | sed 's/^/        | /'
    fi
}

# expect_not <название> <подстрока> <вывод>
expect_not() {
    name=$1
    needle=$2
    haystack=$3
    if printf '%s' "$haystack" | grep -qF -- "$needle"; then
        FAIL=$((FAIL + 1))
        printf '  ФЕЙЛ  %s — лишнее «%s»\n' "$name" "$needle"
        printf '%s\n' "$haystack" | sed 's/^/        | /'
    else
        PASS=$((PASS + 1))
        printf '  ок    %s\n' "$name"
    fi
}

# block <номер> <вывод> — только первый блок до строки «.»; в сценарии их несколько.
block() {
    printf '%s\n' "$2" | awk -v want="$1" 'BEGIN { n = 0 } /^\.$/ { n++; next } n == want - 1 { print }'
}

# Бинарь берём из ответа cargo, а не из угаданного `target/`: иначе скрипт живёт
# только в том каталоге, где его писали. Готовый бинарь можно передать: TN_BIN=…
BIN="${TN_BIN:-}"
if [ -z "$BIN" ]; then
    printf 'сборка tn-tui: '
    # stdout — JSON для нас, stderr — обычные сообщения сборки для человека.
    BIN=$(cargo build -q -p tn-tui --message-format=json-render-diagnostics \
        | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | grep -E '/tn-tui$' | tail -1)
    printf 'ок\n'
fi
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "нет бинаря tn-tui (соберите: cargo build -p tn-tui или задайте TN_BIN)" >&2
    exit 1
fi
printf 'бинарь: %s\n\n' "$BIN"

# ---- экраны и клавиши -------------------------------------------------------
fresh screens
printf 'экраны и панели\n'
out=$(tn 'screen
quit
')
expect 'две панели в одном экране' '---- right ----' "$out"
expect 'файлы левой панели видны' 'apple.txt' "$out"
expect 'каталоги с завершающей /' 'sub/' "$out"
expect_not 'скрытые по умолчанию не видны' '.hidden.txt' "$out"

out=$(tn 'key ctrl-h
screen
quit
')
expect 'Ctrl+H показывает скрытые' '.hidden.txt' "$out"

printf '\nклавиши\n'
out=$(tn 'key tab
state
quit
')
expect 'Tab переключает панель' '"active":"right"' "$out"
out=$(tn 'key tab
key tab
state
quit
')
expect 'и возвращает' '"active":"left"' "$out"

# ---- отметки ----------------------------------------------------------------
fresh marks
printf '\nотметки и маски\n'
out=$(tn 'mark apple.txt
status
quit
')
expect 'маска отметила файл' 'marks 1' "$out"
out=$(tn 'mark apple.txt
invert
status
quit
')
expect 'инверсия отметила остальное' 'marks 3' "$out"
out=$(tn 'mark *.txt
key ctrl-shift-a
status
quit
')
expect 'Ctrl+Shift+A снимает всё' 'marks 0' "$out"

# ---- фильтр -----------------------------------------------------------------
fresh filter
printf '\nбыстрый фильтр\n'
out=$(tn 'key ctrl-s
type app
screen
quit
')
expect 'фильтр применён на набор' 'filter="app"' "$out"
expect_not 'отфильтрованное скрыто' 'banana.txt' "$out"
out=$(tn 'key ctrl-s
type app
key escape
screen
quit
')
expect 'Esc снял фильтр' 'filter="-"' "$out"
expect 'и вернул файлы' 'banana.txt' "$out"

# ---- вид и история ----------------------------------------------------------
fresh view
printf '\nсортировка и история\n'
out=$(tn 'sort size
screen
quit
')
expect 'сортировка по размеру' 'sort=size' "$out"
out=$(tn "cd $LEFT/sub
history back
state
quit
")
expect 'история возвращает в каталог' "\"path\":\"$LEFT\"" "$out"

# ---- копия и конфликт -------------------------------------------------------
fresh copy
printf '\nоперации\n'
out=$(tn 'mark apple.txt
key f5
wait
state
quit
')
expect 'копия поставлена в очередь' 'queued: 1' "$out"
expect 'копия выполнена' '"kind":"copy","files":1' "$out"
out=$(tn 'screen
quit
')
expect 'файл на месте в правой панели' 'apple.txt' "$(block 1 "$out")"

printf '\nконфликт не затирает\n'
out=$(tn 'mark apple.txt
key f5
wait
state
quit
')
expect 'конфликт открыл диалог' '"kind":"conflict"' "$out"
out=$(tn 'mark apple.txt
key f5
wait
answer skip
wait
state
quit
')
expect 'после «Пропустить» очередь пуста' '"open":0' "$out"

# ---- отмена (в одной сессии: журнал живёт в памяти) -------------------------
fresh undo
printf '\nотмена\n'
out=$(tn 'mark banana.txt
key f5
wait
key ctrl-z
wait
cd '"$RIGHT"'
screen
quit
')
expect_not 'Ctrl+Z убрал копию' 'banana.txt' "$out"

# ---- создание и переименование ---------------------------------------------
fresh mkdir
printf '\nсоздание, переименование\n'
out=$(tn 'key f7
type newdir
key enter
wait
screen
quit
')
expect 'F7 создаёт каталог' 'newdir/' "$out"

fresh rename
out=$(tn 'cursor 5
key shift-f6
type renamed
key enter
wait
screen
quit
')
expect 'Shift+F6 переименовывает (набор заменяет основу)' 'renamed.txt' "$out"
expect_not 'старого имени нет' 'banana.txt' "$out"

# ---- размер каталога --------------------------------------------------------
fresh size
printf '\nразмер каталога\n'
out=$(tn 'cursor 3
key space
wait
screen --sizes
quit
')
expect 'Space считает вес каталога' '5000' "$out"

# ---- вкладки ----------------------------------------------------------------
fresh tabs
printf '\nвкладки\n'
out=$(tn 'tab new
state
quit
')
expect 'новая вкладка' '"count":2' "$out"
out=$(tn 'tab new
tab close
tab reopen
state
quit
')
last_state=$(printf '%s\n' "$out" | grep -F '{"active"' | tail -1)
expect 'закрытая вкладка вернулась' '"count":2' "$last_state"
expect 'и история закрытий пуста' '"active":1' "$last_state"
out=$(tn 'tab close
quit
')
expect 'последнюю вкладку не закрыть' 'last-tab' "$out"

# ---- двухфазное чтение ------------------------------------------------------
printf '\nдвухфазное чтение\n'
big="$FX/big"
mkdir -p "$big"
i=0
while [ "$i" -lt 2500 ]; do
    : >"$big/file-$(printf '%05d' "$i").txt"
    i=$((i + 1))
done
left="$LEFT"
LEFT="$big"
out=$(printf 'stats\nquit\n' | "$BIN" --left "$big" --right "$big" 2>&1)
LEFT="$left"
expect 'большой каталог пришёл партиями' 'batches=' "$out"
expect_not 'и не одной партией' 'batches=1 ' "$out"

# ---- ошибки, меню, палитра --------------------------------------------------
fresh errors
printf '\nчестные ошибки\n'
out=$(tn 'cd /nonexistent-tn-smoke
quit
')
expect 'нет каталога — ошибка' 'error:' "$out"
out=$(tn 'cmd edit
quit
')
expect 'нереализованное названо' 'not-implemented: edit' "$out"
printf 'строка один\nстрока два\n' >"$LEFT/view.txt"
out=$(tn 'cmd refresh
view open '$LEFT'/view.txt
view
view close
view
quit
')
expect 'просмотр показывает файл' 'строка два' "$out"
expect 'просмотр закрыт по команде' 'none' "$out"

printf '\nменю, палитра, низ окна\n'
out=$(tn 'menu
quit
')
expect 'меню открывается разделом' '== Файлы ==' "$out"
expect 'пункт без реализации помечен' 'не реализовано' "$out"
out=$(tn 'bottombar
quit
')
expect 'нижняя строка с клавишами' 'F5' "$out"
out=$(tn 'palette
quit
')
expect 'палитра из того же реестра' 'switch_pane' "$out"

printf '\nитог: %s ок, %s провалов\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
