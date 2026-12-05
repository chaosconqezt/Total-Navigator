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
# Git Bash: бинарь — нативный процесс, поэтому путь к фикстуре тоже нативный,
# иначе `/tmp/...` в ответах не совпадёт с `C:/...`.
if command -v cygpath >/dev/null 2>&1; then
    FX=$(cygpath -m "$FX")
fi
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

# То же, но с буфером обмена в памяти: `tn-tui` без окна системного буфера не
# трогает (как в ssh), поэтому «что легло в буфер» видно только так.
tnm() {
    printf '%s' "$1" | TN_CLIPBOARD=memory "$BIN" --left "$LEFT" --right "$RIGHT" 2>&1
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
        | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | grep -E 'tn-tui(\.exe)?$' | tail -1)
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

# Заход 12: диапазон `Shift+↓` живёт до первого постороннего действия.
# Возврат на `..` и назад: `..` не отмечается, лишней отметки не остаётся.
out=$(tn 'key shift-down
key shift-up
status
quit
')
expect 'возврат на .. ничего не отмечает' 'marks 0' "$out"

# Массовая операция рвёт снимок диапазона: `Ctrl+Shift+A` снял всё, и новый
# `Shift+↓` считает с чистого листа, а не с прежнего диапазона.
out=$(tn 'key shift-down
key shift-down
key ctrl-shift-a
key shift-down
status
quit
')
expect 'массовая операция рвёт диапазон' 'marks 2' "$out"

# `Insert` ставит отметку и уводит курсор, но диапазон продолжается от
# отмеченной строки: `Shift+↓` сразу после `Insert` даёт три строки.
out=$(tn 'key down
key down
key insert
key shift-down
status
quit
')
expect 'диапазон продолжается после Insert' 'marks 3' "$out"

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
state
quit
')
expect 'копия сначала спрашивает назначение' '"kind":"transfer-copy"' "$out"
out=$(tn 'mark apple.txt
key f5
answer copy
wait
state
quit
')
expect 'копия выполнена' '"kind":"copy","files":1' "$out"
out=$(tn 'screen
quit
')
expect 'файл на месте в правой панели' 'apple.txt' "$(block 1 "$out")"

printf '\nконфликт не затирает\n'
out=$(tn 'mark apple.txt
key f5
answer copy
wait
state
quit
')
expect 'конфликт открыл диалог' '"kind":"conflict"' "$out"
out=$(tn 'mark apple.txt
key f5
answer copy
wait
answer skip
wait
state
quit
')
expect 'после «Пропустить» очередь пуста' '"open":0' "$out"

# ---- отмены файловых операций нет (FM-76) -----------------------------------
fresh undo
printf '\nотмена снесена\n'
out=$(tn 'mark banana.txt
key f5
answer copy
wait
key ctrl-z
wait
cd '"$RIGHT"'
screen
quit
')
expect 'Ctrl+Z ничего не отменяет: копия на месте' 'banana.txt' "$out"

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
out=$(tn 'cmd properties
quit
')
expect 'свойства отвечают диалогом' 'question: Свойства' "$out"
out=$(tn 'key escape
cmd no-such-command
quit
')
expect 'неизвестная команда названа' 'unknown-command: no-such-command' "$out"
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
printf 'строка один\n' >"$LEFT/edit.txt"
out=$(tn 'edit open '$LEFT'/edit.txt
edit type Z
edit save
edit close
quit
')
expect 'правка открывается и пишется' 'ok' "$out"
expect 'набранное на диске' 'Zстрока один' "$(cat "$LEFT/edit.txt")"

# `FM-95`: режим замены переключается **из окна**, а не только дверью `edit replace-regex`.
# Команда та же, что стоит пунктом в меню окна правки, и клавиша у неё — `Ctrl+Alt+R`.
printf 'foo1 foo2\n' >"$LEFT/regex.txt"
out=$(tn 'edit open '$LEFT'/regex.txt
cmd toggle_replace_regex
state
quit
')
expect 'режим замены включён из окна' '"replace_regex":"on"' "$out"
out=$(tn 'edit open '$LEFT'/regex.txt
cmd toggle_replace_regex
cmd toggle_replace_regex
state
quit
')
expect 'режим замены выключается тем же входом' '"replace_regex":"off"' "$out"

# `FM-95`: снимок каталога доступен из окна — дверь `dir_snapshot` делает то же,
# что `snapshot take`, а следующим нажатием — `snapshot compare`.
fresh window-door
out=$(tn 'cmd dir_snapshot
wait
state
quit
')
expect 'снимок снят входом из окна' '"last":{"name":"left' "$out"
# Файлы и байты — из снимка, а не из каталога: в `left` два пустых файла и скрытый.
expect 'в снимке названы файлы' '"saved":true' "$out"
out=$(tn 'cmd dir_snapshot
wait
cmd dir_snapshot
wait
state
quit
')
expect 'второе нажатие сравнило с снимком' '"diff":{"name"' "$out"

# `FM-95`: проверка копии (`FM-60`) двигается из окна по кругу — та же дверь, что `verify`.
out=$(tn 'cmd cycle_verify
state
quit
')
expect 'проверка копии включена из окна' '"verify":"size"' "$out"
out=$(tn 'cmd cycle_verify
cmd cycle_verify
cmd cycle_verify
cmd cycle_verify
state
quit
')
expect 'четыре шага вернули проверку к off' '"verify":"off"' "$out"

# `FM-97`: четыре экрана, у которых раньше была только дверь протокола. Команды те же,
# что стоят пунктами в меню «Custom», и клавиши у них `Ctrl+Alt+L`/`O`/`I`/`F`.
fresh screens
out=$(tn 'cmd trash_list
quit
')
expect 'корзина пуста — отказ, а не пустой список' 'error: trash-empty' "$out"
out=$(tn 'cmd leftover_parts
quit
')
expect 'нет остатков — отказ с именем' 'error: no-leftovers' "$out"
out=$(tn 'cmd find_duplicates
wait
quit
')
expect 'одинаковые файлы ищутся из окна' 'ok' "$out"
out=$(tn 'cmd recovery
dialog
quit
')
expect 'журнал аварии открывается отчётом' 'Возврат после аварии' "$out"

# Дерево каталогов (`FM-35`): модель умела всё пять действий, протокол — ничего,
# а в меню стояла заглушка «Дерево каталогов». Теперь дверь одна на `Ctrl+F8`,
# пункт «Вид» и мышь.
fresh tree
out=$(tn "tree
tree toggle left $LEFT
rows panel 20
screen
quit
")
expect 'дерево включается дверью' 'ok' "$out"
expect 'дерево раскрывает текущий каталог' 'sub' "$out"
out=$(tn 'tree on
tree on
quit
')
expect 'tree on повторно — ok, а не выключение' 'ok' "$out"
out=$(tn 'tree toggle left /nope-nowhere
quit
')
expect 'tree по несуществующему пути — отказ с именем' 'error: tree-node-not-found' "$out"
out=$(tn 'tree enter
quit
')
expect 'tree enter не падает без дерева' 'ok' "$out"
out=$(tn 'cmd directory_tree
quit
')
expect 'команда дерева разбирается' 'ok' "$out"

# Выделение и буфер обмена в правке: текст, а не файлы. Буфер — в памяти, чтобы
# проверка не трогала системный (то же, что делает агент в `tn-tui`).
printf 'alpha beta\n' >"$LEFT/clip.txt"
out=$(TN_CLIPBOARD=memory tn 'edit open '$LEFT'/clip.txt
edit copy
key ctrl-a
state
edit copy
key escape
state
key ctrl-home
edit paste
edit save
quit
')
expect 'без выделения копировать нечего' 'error: nothing-selected' "$out"
# Пока не выделено — `selection: null`; после `Ctrl+A` — весь файл.
expect 'до выделения пусто' '"selection":null' "$out"
expect 'Ctrl+A выделяет весь текст' '"selection":{"start":[0,0],"end":[1,0],"chars":11,"lines":2,"words":2}' "$out"
expect 'вставка в начало файла' 'alpha beta' "$(head -1 "$LEFT/clip.txt")"
expect 'текст удвоился' 'alpha betaalpha beta' "$(tr -d '\n' <"$LEFT/clip.txt")"

# Закрытие изменённой правки — вопрос, а не отказ в пустоту.
printf 'keep\n' >"$LEFT/ask.txt"
out=$(tn 'edit open '$LEFT'/ask.txt
edit type X
key escape
state
answer discard
state
quit
')
expect 'закрытие спрашивает' 'question: Сохранить изменения?' "$out"
expect 'вид диалога — вопрос правки' '"kind":"confirm-editor-save"' "$out"
expect 'три кнопки у вопроса' '"choices":["save","discard","cancel"]' "$out"
expect 'после «не сохранять» окно закрыто' '"editor":null' "$out"
expect 'правка не записана' 'keep' "$(cat "$LEFT/ask.txt")"

# `F5` в изменённой правке — тоже вопрос, с видимым отказом и отказом по умолчанию.
out=$(tn 'edit open '$LEFT'/ask.txt
edit type Y
key f5
state
answer cancel
state
quit
')
expect 'перечитывание спрашивает' 'question: Перечитать с диска?' "$out"
expect 'вид диалога — вопрос перечитывания' '"kind":"confirm-editor-reload"' "$out"
expect 'по умолчанию выбран отказ' '"selected":"cancel"' "$out"
expect 'после «Отмены» буфер цел' '"dirty":true' "$out"

# Удаление: у вопроса есть третья кнопка, «Отмена» ничего не удаляет.
printf 'stay\n' >"$LEFT/stay.txt"
out=$(tn 'filter stay.txt
cursor 2
key shift-delete
state
answer cancel
quit
')
expect 'удаление спрашивает с «Отменой»' '"choices":["yes","no","cancel"]' "$out"
expect 'отмена не удалила файл' 'stay' "$(cat "$LEFT/stay.txt" 2>/dev/null)"

# Меню под заголовком окна правки: разделы, пункты, `✗` у нереализованного.
printf 'b\n' >"$LEFT/mark.txt"
out=$(tn 'edit open '$LEFT'/mark.txt
editor menu
quit
')
expect 'меню правки: раздел «Markdown»' 'Markdown' "$out"
expect 'меню правки: нереализованное помечено' '✗ Сохранить копию…' "$out"
# Дверь протокола (`WindowEntry::Action`) — не клавиша: в колонке клавиши её быть не должно.
expect_not 'меню правки: дверь не притворяется клавишей' 'SAVEAS' "$out"
expect 'меню правки: подпись клавиши по-человечески' 'Ctrl+Shift+K' "$out"
expect 'меню правки: состояние в подписи' 'Сейчас: UTF-8' "$out"
expect 'меню правки: пункт без клавиши не подписан' 'Сортировать строки' "$out"

# Пункт меню жмёт ту же дверь, что клавиша: «Сохранить» пишет файл.
printf 'b\n' >"$LEFT/mark.txt"
out=$(tn 'edit open '$LEFT'/mark.txt
type X
editor menu file 0
quit
')
expect 'пункт меню «Сохранить» сработал' 'ok' "$out"
expect 'файл записан пунктом меню' 'Xb' "$(head -1 "$LEFT/mark.txt")"
# Пункт-`✗` виден и честно отказывает (0 «Сохранить», 1 «Перечитать», 3 «Сохранить как…», 4 «Сохранить копию…»).
out=$(tn 'edit open '$LEFT'/mark.txt
editor menu file 4
quit
')
expect 'нереализованный пункт отказывает' 'error: menu-missing:' "$out"
# «Сохранить как…» — работающий пункт: открывает диалог пути, а не отказывает.
out=$(tn 'edit open '$LEFT'/mark.txt
editor menu file 3
quit
')
expect 'заработавший пункт открывает диалог' 'question: Сохранить как' "$out"
# Открытый раздел — состояние модели, а не память окна.
out=$(tn 'edit open '$LEFT'/mark.txt
editor menu open 3
edit
quit
')
expect 'раздел меню открыт по номеру' '[Markdown]' "$out"

# Преобразования текста и разметка — двери меню (пишутся `editor save`).
printf 'b\na\n' >"$LEFT/sort.txt"
out=$(tn 'edit open '$LEFT'/sort.txt
editor transform sort
editor save
quit
')
expect 'сортировка строк' 'a' "$(head -1 "$LEFT/sort.txt")"
printf 'let x = 1;\n' >"$LEFT/main.rs"
out=$(tn 'edit open '$LEFT'/main.rs
key ctrl-/
editor save
quit
')
expect 'комментарий у .rs — `//`' '// let x = 1;' "$(head -1 "$LEFT/main.rs")"
printf 'нет маркера\n' >"$LEFT/plain.txt"
out=$(tn 'edit open '$LEFT'/plain.txt
editor transform comment
quit
')
expect 'у .txt маркера комментария нет' 'error: no-comment' "$out"
printf 'текст\n' >"$LEFT/doc.md"
out=$(tn 'edit open '$LEFT'/doc.md
key ctrl-a
editor md bold
editor save
quit
')
expect 'жирный вокруг выделения' '**текст' "$(head -1 "$LEFT/doc.md")"
printf 'Заголовок\n' >"$LEFT/head.md"
out=$(tn 'edit open '$LEFT'/head.md
editor md heading
editor save
quit
')
expect 'заголовок — префикс строки' '# Заголовок' "$(head -1 "$LEFT/head.md")"

# Строка: дублировать, подвинуть; `Ctrl+S` пишет файл, как `F2`.
printf 'one\n' >"$LEFT/lines.txt"
out=$(tn 'edit open '$LEFT'/lines.txt
key ctrl-d
key ctrl-s
quit
')
expect 'строка продублирована' 'one' "$(head -1 "$LEFT/lines.txt")"
expect '`Ctrl+S` записал файл' 'one' "$(sed -n 2p "$LEFT/lines.txt")"

# Меню окна просмотра и соседи по каталогу.
printf 'one\n' >"$LEFT/f1.txt"
printf 'two\n' >"$LEFT/f2.txt"
out=$(tn 'view open '$LEFT'/f1.txt
view menu
quit
')
# Меню просмотра — карта Lister (Файл, Правка, Вид, Кодировка), затем наш раздел «Дополнительно»; у TC-пунктов,
# которых у нас нет, стоит `✗`, у наших — наша клавиша.
expect 'меню просмотра: разделы как в Lister' 'Правка' "$out"
expect 'меню просмотра: наш раздел' 'Дополнительно' "$out"
expect 'меню просмотра: кодовая страница без декодера помечена' '✗ Греческая' "$out"
expect 'меню просмотра: выбранная кодировка отмечена' '● Настроенная для текущего шрифта' "$out"
expect 'меню просмотра: наш пункт жмёт нашу клавишу' 'Следующий файл' "$out"
# Раскрывашка меню окна — состояние модели: `open` раскрывает, стрелки ходят по выбираемым
# строкам (мимо `✗` и разделителей), `Enter` жмёт и сворачивает, `Esc` сворачивает без действия.
out=$(tn 'view open '$LEFT'/f1.txt
view menu open 0
state
key down
key down
key down
key down
state
key enter
state
quit
')
expect 'меню окна: раскрыто по open' '"window_menu":{"editor":{"section":0,"shown":false,"item":null},"viewer":{"section":0,"shown":true' "$out"
expect 'меню окна: стрелки идут мимо крестика и разделителя' '"shown":true,"item":6' "$out"
expect 'меню окна: Enter жмёт пункт и сворачивает' '"viewer":{"section":0,"shown":false,"item":null}' "$out"
out=$(tn 'view open '$LEFT'/f1.txt
view menu open 2
state
key left
state
key escape
state
view switch-file
quit
')
expect 'меню окна: стрелка влево — соседний раздел' '"viewer":{"section":1,"shown":true' "$out"
# `Esc` свернул меню, а не окно: просмотр всё ещё открыт (`switch-file` спрашивает файл).
expect 'меню окна: Esc сворачивает меню, окно остаётся' 'question: Переключить файл' "$out"
out=$(tn 'view open '$LEFT'/f1.txt
view next-file
state
quit
')
expect 'соседний файл каталога' 'f2.txt' "$out"
# Дочитывание хвоста: файл вырос — окно перечитало.
printf 'one\n' >"$LEFT/tail.log"
out=$(tn 'view open '$LEFT'/tail.log
view follow on
quit
')
expect 'follow включается' 'ok' "$out"

# Заход 32: статистика документа, оглавление и справка в том же окне.
printf '# Начало\n\nтекст текст\n\n## Второй раздел\n' >"$LEFT/note.md"
out=$(tn 'view open '$LEFT'/note.md
view stats
quit
')
expect 'статистика документа: строки, слова, знаки' 'строк: 5 · слов: ' "$out"
out=$(tn 'view open '$LEFT'/note.md
view outline
quit
')
expect 'оглавление: заголовок с номером строки файла' '1. Начало — строка 1' "$out"
expect 'оглавление: вложенность отступом' '   Второй раздел — строка 5' "$out"
out=$(tn 'view open '$LEFT'/note.md
view heading второй
quit
')
expect 'переход к заголовку по части названия' 'ok' "$out"
out=$(tn 'view open '$LEFT'/note.md
state
quit
')
expect 'в состоянии: сколько заголовков' '"headings":2' "$out"
expect 'в состоянии: статистика словами' '"words":7' "$out"
out=$(tn 'view open '$LEFT'/f1.txt
view outline
quit
')
expect 'у файла без заголовков — none, а не пустой список' 'none' "$out"
out=$(tn 'view help markdown
view
quit
')
expect 'шпаргалка по Markdown — в окне просмотра' 'Шпаргалка по Markdown' "$out"
expect 'в шпаргалке названы маркеры панели' 'Жирный' "$out"
expect 'шпаргалка честна о том, чего нет' 'HTML' "$out"
expect 'футер справки говорит, чем закрыть' 'Esc — назад' "$out"
out=$(tn 'view help keys
view
quit
')
expect 'шпаргалка клавиш собирается из меню окон' 'Клавиши окон' "$out"
out=$(tn 'view open '$LEFT'/note.md
key f1
state
quit
')
expect 'F1 открывает справку' '"builtin":"markdown"' "$out"
out=$(tn 'view open '$LEFT'/note.md
key f1
key escape
state
quit
')
expect 'Esc из справки возвращает файл' '"builtin":null' "$out"
expect 'и это тот же файл' 'note.md' "$out"
out=$(tn 'view help nonsense
quit
')
expect 'незнакомая справка — честный отказ' 'error: unknown-sheet: nonsense' "$out"
out=$(tn 'view open '$LEFT'/note.md
view menu features 0
quit
')
expect 'пункт раздела «Фичи» не нажимается' 'error: menu-missing' "$out"
# Кодировка по выбору: байты E9 E8 читаются выбранной страницей, авто возвращает определитель.
printf '\351\350\n' >"$LEFT/cp.txt"
out=$(tn 'view open '$LEFT'/cp.txt
view encoding
view encoding Windows-1251
view
state
quit
')
expect 'кодировка: до выбора — авто' 'выбрано: auto' "$out"
expect 'кодировка: выбранная страница декодирует' 'йи' "$out"
expect 'кодировка: выбор виден в state' '"encoding_auto":false' "$out"
out=$(tn 'view open '$LEFT'/cp.txt
view encoding koi8-r
view encoding nonsense
quit
')
expect 'кодировка: имя без регистра и дефисов' 'ok' "$out"
expect 'кодировка: неизвестное имя — отказ' 'error: unknown-encoding: nonsense' "$out"
# Режимы «Вид → 1…5»: hex для любого файла, HTML без тегов, «Графика» на тексте отказывает.
printf '<html><h1>Title</h1><p>a<br>b</p></html>\n' >"$LEFT/page.html"
out=$(tn 'view open '$LEFT'/page.html
view mode
view mode html
view
view mode nonsense
view mode image
quit\n')
expect 'режим: без выбора — авто' 'mode: auto' "$out"
expect 'режим: html без тегов' ' Title' "$out"
expect_not 'режим: html снял теги' '<h1>' "$out"
expect 'режим: неизвестное имя — отказ' 'error: unknown-mode: nonsense' "$out"
out=$(tn 'view open '$LEFT'/page.html
view mode hex
view
view mode
state
view mode image
quit\n')
expect 'режим: графика на не-картинке — отказ' 'error: not-an-image:' "$out"
expect 'режим: hex любого файла' '00000000  3C 68 74 6D 6C' "$out"
expect 'режим: выбор виден в state' '"mode":"hex"' "$out"
# Копия без сессии честно отказывает; список просмотренных открывается диалогом; «Сохранить как…» пишет.
out=$(tn 'view open '$LEFT'/page.html
view mode html
view copy
view switch-file
key escape
view save-as '$LEFT'/saved.txt
view save-as '$LEFT'/saved.txt
quit\n')
expect 'копировать как текст: без буфера — отказ' 'error: no-clipboard' "$out"
expect 'переключить файл: список просмотренных' 'question: Переключить файл' "$out"
expect 'сохранить как: запись' 'ok' "$out"
expect 'сохранить как: существующее не затирается' 'error: already-exists' "$out"
expect 'сохранить как: текст без тегов' 'Title' "$(cat "$LEFT/saved.txt")"
out=$(tn 'view menu
quit\n')
expect 'меню просмотра: режим Lister с точкой' 'Шестнадцатеричный' "$out"
expect 'раздел «Фичи» виден в меню просмотра' '✗ Сплит: исходник и разметка' "$out"

printf '\nменю, палитра, низ окна\n'
out=$(tn 'menu
quit
')
expect 'меню открывается разделом' '== Файлы ==' "$out"
expect 'меню по скрину TC: свойства на месте' 'Показать диалог свойств' "$out"
expect 'меню по скрину TC: пункт без функции с крестиком' '✗ Печать' "$out"
expect 'меню по скрину TC: выход последним' 'Alt+F4' "$out"
expect_not 'меню по скрину TC: файловых операций в меню нет' '  Копировать' "$out"
# Alt-мнемоники меню-бара (round 61): буква открывает раздел по имени, а не по
# номеру — перестановка разделов не ломает клавишу.
out=$(tn 'key alt-v
state
quit
')
expect 'Alt+V открывает «Вид»' '"section_id":"show"' "$out"
out=$(tn 'menu tools_menu
state
quit
')
expect 'menu <id> открывает раздел по имени' '"section_id":"tools_menu"' "$out"
out=$(tn 'menu nosuch
quit
')
expect 'неизвестное имя раздела — ошибка' 'error: no-section' "$out"
# Атрибуты: на Unix диалог показывает права, буква `s` (системный) — честный отказ.
out=$(tn 'cmd attributes
state
quit
')
# Подсказка диалога разная на Unix (права) и Windows (буквы атрибутов), поэтому
# проверяется сам диалог и то, что поле заполнено текущим значением.
# Вид окна — `properties`: с захода 29 «Атрибуты» открывают то же окно, что и
# «Свойства» (`docs/UI.md` §6), отдельного `attributes` в протоколе больше нет.
expect 'диалог атрибутов открывается' '"kind":"properties"' "$out"
expect 'в поле — текущее значение' '"text":"' "$out"
# Применение прав проверяется в `tn-shell` (там курсор точно на файле): здесь
# курсор стоит на `..`, и `640` на каталоге снял бы обход у всей фикстуры.
out=$(tn 'menu at 1
menu
quit
')
expect 'меню «Выделение» по скрину TC: группа по маске' 'Выделить группу…' "$out"
expect 'меню «Выделение» по скрину TC: сохранение выделения с клавишей TC' 'Num /' "$out"
expect 'меню «Выделение» по скрину TC: сравнение каталогов' 'Сравнить каталоги' "$out"
out=$(tn 'menu at 2
menu
quit
')
expect 'меню «Навигация» по скрину TC: назад/вперёд с клавишами' 'Alt+Left' "$out"
expect 'меню «Навигация» по скрину TC: дерево каталогов' 'Дерево каталогов…' "$out"
expect 'меню «Навигация» по скрину TC: обновление панели' 'Обновить содержимое панели' "$out"
expect 'меню «Навигация» по скрину TC: обмен панелями' 'Поменять местами панели (активные вкладки)' "$out"
out=$(tn 'menu at 3
menu
quit
')
expect 'меню «Вид» по скрину TC: краткий/подробный с клавишами' 'Ctrl+F1' "$out"
expect 'меню «Вид» по скрину TC: сортировка по дате/времени' 'По дате/времени' "$out"
expect 'меню «Вид» по скрину TC: фильтр с клавишей TC' 'Ctrl+F12' "$out"
expect_not 'сети и FTP в меню нет вовсе' 'FTP' "$out"
out=$(tn 'menu at 4
menu
quit
')
expect 'меню «Вкладки» по скрину TC: новая вкладка' 'Новая вкладка для текущей папки' "$out"
expect 'меню «Вкладки» по скрину TC: блокировка' 'Блокировка/Разблокировка вкладки' "$out"
expect 'меню «Вкладки» по скрину TC: закрыть все' 'Закрыть все вкладки' "$out"
out=$(tn 'menu at 5
menu
quit
')
expect 'меню «Конфигурация» по скрину TC: одна настройка' 'Настройка…' "$out"
expect_not 'меню «Конфигурация»: наших экранов в меню нет' 'Настройка клавиш' "$out"
out=$(tn 'menu at 6
menu
quit
')
expect 'меню «Инструменты» по скрину TC: буфер рабочий' 'Копировать выбранные файлы в буфер' "$out"
expect 'меню «Инструменты» по скрину TC: синхронизация каталогов' 'Синхронизировать каталоги…' "$out"
expect_not 'меню «Инструменты»: спорных пунктов нет' 'Информация о системе' "$out"
out=$(tn 'menu at 7
menu
quit
')
expect 'раздел «Наше»: палитра команд' 'Палитра команд' "$out"
expect 'раздел «Наше»: убрать остатки операций' 'Убрать остатки операций' "$out"
expect 'раздел «Наше»: быстрый фильтр' 'Быстрый фильтр' "$out"
out=$(tn 'menu at 8
menu
quit
')
expect 'меню «Справка» по скрину TC: содержание' 'Содержание' "$out"
expect 'меню «Справка» по скрину TC: горячие клавиши' 'Горячие клавиши' "$out"
out=$(tn 'bottombar
quit
')
expect 'нижняя строка с клавишами' 'F5' "$out"
expect 'нижняя строка: подписи как в TC' 'F5 Копирование' "$out"
expect 'нижняя строка: последняя ячейка — выход' 'Alt+F4 Выход' "$out"
expect_not 'нижняя строка: палитры там нет' 'Палитра команд' "$out"
out=$(tn 'menu at 3
menu
quit
')
expect 'меню «Вид»: ветка стала рабочим пунктом' 'Показать все файлы без подкаталогов  ' "$out"
expect 'меню «Вид»: ветка по выделенному остаётся крестиком' 'Показать все файлы без подкаталогов (в выделенном)' "$out"
# Автопроверка JSON/TOML и HEX-палитра: файлы кладутся в фикстуру на месте.
fresh check
printf '{\n  "a": ,\n}\n' >"$LEFT/broken.json"
printf 'a { color: #FF0000; }\nb { color: #FF0000; }\n' >"$LEFT/style.css"
out=$(tn "edit open $LEFT/broken.json
state
quit
")
expect 'автопроверка: ошибка JSON в состоянии' '"check":{"kind":"json","status":"invalid","line":2' "$out"
out=$(tn "edit open $LEFT/style.css
colors
recolor 0 #00ff00
colors
quit
")
expect 'HEX-палитра: цвет найден дважды' '#FF0000 ×2' "$out"
expect 'HEX-палитра: замена всех вхождений' '#00FF00 ×2' "$out"
out=$(tn 'state
quit
')
expect 'состояние: сводка панели' 'файлов: 0 из' "$out"
expect 'состояние: ветка по умолчанию выключена' '"branch":false' "$out"
out=$(tn 'key ctrl-b
state
key backspace
state
quit
')
expect 'ветка: Ctrl+B включается' '"branch":true' "$out"
expect 'ветка: Backspace выключает' '"branch":false' "$out"
out=$(tn 'palette
quit
')
expect 'палитра из того же реестра' 'switch_pane' "$out"
# Заход 1: вид панели, отметки, суммы, разбиение, права, ярлык.
out=$(tn 'key ctrl-f1
state
key ctrl-f2
quit
')
expect 'краткий вид: Ctrl+F1' '"view":"brief"' "$out"
expect 'подробный вид: Ctrl+F2' '"view":"detailed"' "$out"
out=$(tn 'cmd mark_files
cmd filter_marked
state
cmd filter_marked
state
quit
')
expect 'только выделенные включён' '"marked_only":true' "$out"
expect 'только выделенные снят' '"marked_only":false' "$out"
out=$(tn 'cmd open_tab_here
state
quit
')
expect 'новая вкладка из папки под курсором' '"tabs":{"count":2' "$out"
out=$(tn 'cmd reverse_sort
state
quit
')
expect 'обратный порядок: направление перевернулось' '"ascending":false' "$out"
out=$(tn 'cmd target_equals_source
state
quit
')
expect 'получатель = источнику: одна папка на двух панелях' '"path":"' "$out"
out=$(tn 'key ctrl-b
cmd mark_same_path
state
cmd unmark_same_path
state
quit
')
expect 'ветка: отметка «с этим путём»' '"marks":{"count":' "$out"
out=$(tn 'cmd save_selection
cmd unmark_files
cmd restore_selection
state
quit
')
expect 'сохранение/восстановление выделения' '"marks":{"count":' "$out"
fresh checksums
printf '123456789' >"$LEFT/one.bin"
printf 'one.bin CBF43926\n' >"$LEFT/list.sfv"
out=$(tn "filter one.bin
cursor 2
cmd checksums_count
wait
state
quit
")
expect 'суммы: вид отчёта в состоянии' '"kind":"report"' "$out"
expect 'суммы: CRC-32 в отчёте' 'CBF43926' "$out"
expect 'суммы: SHA-256 в отчёте' '15E2B0D3' "$out"
# Проверка списка — работа очереди (аудит 011, A4): отчёт открывается после `wait`.
out=$(tn "filter list.sfv
cursor 2
cmd checksums_verify
wait
state
quit
")
expect 'проверка сумм по .sfv: окно отчёта' 'Проверить CRC-суммы' "$out"
out=$(tn "filter one.bin
cursor 2
cmd split_file
state
quit
")
expect 'разбиение: диалог размера' 'Разбить файл' "$out"
out=$(tn "filter one.bin
cursor 2
cmd attributes
state
quit
")
# Права на Windows — те же атрибуты (`---a`), а не отказ: диалог открывается
# на обеих платформах, отличается только смысл букв.
expect 'права: диалог с текущими правами' 'Свойства: ' "$out"
out=$(tn "filter one.bin
cursor 2
cmd shortcut
quit
")
case "$(uname -s 2>/dev/null || echo unknown)" in
    MINGW*|MSYS*|CYGWIN*)
        # Windows: .lnk без COM не делаем — отказ с причиной, файла нет.
        expect 'ярлык: Windows отвечает отказом' 'error:' "$out"
        if [ ! -e "$RIGHT/one - ярлык.bin" ]; then
            PASS=$((PASS + 1))
            printf '  ок    %s\n' 'ярлык: файл-ссылка не создана'
        else
            FAIL=$((FAIL + 1))
            printf '  ФЕЙЛ  %s\n' 'ярлык: файл-ссылка не создана'
        fi
        ;;
    *)
        expect 'ярлык: создан' 'ok' "$out"
        # Ярлык ложится в каталог другой панели — так его видно рядом с целью.
        if [ -L "$RIGHT/one - ярлык.bin" ]; then
            PASS=$((PASS + 1))
            printf '  ок    %s\n' 'ярлык: файл-ссылка на месте'
        else
            FAIL=$((FAIL + 1))
            printf '  ФЕЙЛ  %s\n' 'ярлык: файл-ссылка на месте'
        fi
        ;;
esac

# Быстрый заход (round 59): раскладка, списки, переключатели, пресеты.
fresh quick
out=$(tn 'cmd panels_stacked
cmd hide_inactive_pane
state
screen
quit
')
expect 'раскладка: панели одна над другой' '"stacked":true' "$out"
expect 'скрыть неактивную панель' '"hide_inactive":true' "$out"
out=$(tn 'key ctrl-d
state
quit
')
expect 'избранное: список с выбором' '"kind":"pick"' "$out"
expect 'избранное: первая строка — добавление' 'добавить текущий каталог' "$out"
out=$(tn 'key alt-down
quit
')
expect 'история каталогов: список' 'История каталогов' "$out"
out=$(tn "cmd lock_tab
cd $FX
state
quit
")
expect 'блокировка вкладки держит панель' 'locked-tab' "$out"
out=$(tn "cmd sync_dirs
cd $FX
state
quit
")
expect 'синхронная смена каталогов' '"sync":true' "$out"
out=$(tn 'cmd watch_dirs
poll
state
quit
')
expect 'слежение за каталогами включено' '"watching":true' "$out"
mkdir -p "$LEFT/watched"
out=$(tn 'cmd watch_dirs
poll
state
quit
')
expect 'слежение: опрос отвечает' 'same' "$out"
out=$(tn 'key ctrl-f11
state
quit
')
expect 'пресет «Программы» ставит маску' '*.sh;*.bin' "$out"
out=$(tn 'cmd exclude_list
state
quit
')
expect 'список исключений включён' '"excludes":true' "$out"
out=$(tn 'cmd edit_path
quit
')
expect 'путь в заголовке панели правится диалогом' 'Путь панели' "$out"
out=$(tn 'cmd dir_sizes_all
state
quit
')
expect 'размеры всех подкаталогов — в очередь' '"queued":' "$out"
# --- Заход 2: сравнение каталогов, выделение в файл, командная строка -------
fresh compare
: >"$RIGHT/apple.txt"
# Сравнение каталогов — работа очереди (аудит 011, A4): отчёт открывается после `wait`.
out=$(tn 'key shift-f2
wait
state
quit
')
expect 'сравнение каталогов открывает отчёт' '"title":"Сравнить каталоги"' "$out"
expect 'сравнение показывает расхождение' 'weight' "$out"
out=$(tn 'cmd compare_dirs_recursive
wait
state
quit
')
expect 'сравнение с подкаталогами' 'Сравнить каталоги (с подкаталогами)' "$out"
out=$(tn 'key shift-f2
quit
' | sed -n 1p)
expect 'сравнение — принято в очередь, а не сделано в потоке окна' 'queued: 1' "$out"

fresh save-selection
out=$(tn 'mark apple.txt
cmd save_selection_file
wait
quit
')
expect 'выделение сохраняется в файл' 'ok' "$out"
expect 'файл выделения появился' 'apple.txt' "$(cat "$LEFT/tn-selection.txt" 2>/dev/null)"
out=$(tn 'unmark all
cmd load_selection_file
wait
state
quit
')
expect 'выделение читается из файла' '"marks":{"count":1' "$out"
# Юникод-вариант уже лежит в том же файле, и перезапись запрещена намеренно:
# чужой файл не затираем (`saving_selection_refuses_to_replace_an_existing_user_file`).
out=$(tn 'mark apple.txt
cmd save_selection_file_ansi
wait
quit
')
expect 'ANSI поверх старого файла — честный отказ' 'already-exists' "$out"
rm -f "$LEFT/tn-selection.txt"
out=$(tn 'mark apple.txt
cmd save_selection_file_ansi
wait
quit
')
expect 'ANSI-вариант сохраняется' 'ok' "$out"
CR=$(tr -cd '\r' <"$LEFT/tn-selection.txt" | wc -c | tr -d ' ')
expect 'в ANSI-файле переводы строк \r\n' '1' "$CR"

fresh command-line
out=$(tn 'cmdline set ls apple.txt
cmdline run
quit
')
expect 'командная строка выполняется' 'question: Команда: ls apple.txt' "$out"
out=$(tn 'cmdline set env
cmdline run
state
quit
')
expect 'вывод команды уходит в отчёт' 'код возврата: 0' "$out"
out=$(tn 'cmdline set echo hi
cmdline run
state
quit
')
expect 'состояние знает про командную строку' '"command_line":{"text":"echo hi","history":1' "$out"
out=$(tn 'key ctrl-p
state
quit
')
expect 'Ctrl+P кладёт путь в командную строку' '"command_line":{"text":"' "$out"
out=$(tn 'cmdline set pwd
cmdline run
key ctrl-e
state
quit
')
expect 'Ctrl+E возвращает прошлую команду' '"text":"pwd"' "$out"

# Поиск файлов `Alt+F7`: маска в подкаталогах, содержимое с номером строки,
# «без подкаталогов», предел и отмена. Фикстура своя: нужен файл в подкаталоге
# и строка с текстом.
fresh search
printf 'fn main() {}\n// needle here\n' >"$LEFT/sub/note.rs"
out=$(tn 'search *.rs
wait
state
quit
')
expect 'поиск по маске видит подкаталоги' '"mask":"*.rs","content":"","regex":false,"subdirs":true,"hits":1' "$out"
out=$(tn 'search *.rs
wait
dialog
quit
')
case "$(uname -s 2>/dev/null || echo unknown)" in
    MINGW*|MSYS*|CYGWIN*)
        expect 'попадание — строкой списка' 'sub\note.rs' "$out"
        ;;
    *)
        expect 'попадание — строкой списка' '/sub/note.rs' "$out"
        ;;
esac
out=$(tn 'search shallow *.rs
wait
state
quit
')
expect 'без подкаталогов — только текущий каталог' '"subdirs":false,"hits":0' "$out"
out=$(tn 'search content needle
wait
state
dialog
quit
')
expect 'поиск по содержимому: номер строки' ':2: // needle here' "$out"
expect 'итог поиска в состоянии' '"content":"needle","regex":false,"subdirs":true,"hits":1' "$out"
# Предел: 10 000 попаданий — фикстура из 10 001 файла (создаётся один раз).
mkdir -p "$LEFT/many"
i=0
while [ "$i" -lt 10001 ]; do : >"$LEFT/many/f$i.txt"; i=$((i + 1)); done
out=$(tn 'search *.txt
wait
state
quit
')
expect 'предел попаданий честно виден' '"truncated":true' "$out"
rm -rf "$LEFT/many"
# Пауза очереди делает проверку детерминированной: задача ждёт, а не бежит.
out=$(tn 'pause
search *.rs
search cancel
resume
wait
state
quit
')
expect 'отмена поиска видна в состоянии' '"cancelled":true' "$out"
# Esc без открытого фильтра — тоже отмена (клавиша, а не только протокол).
out=$(tn 'pause
search *.rs
key escape
resume
wait
state
quit
')
expect 'Esc останавливает обход' '"cancelled":true' "$out"
out=$(tn 'search
dialog
quit
')
expect 'форма поиска: четыре поля' 'Маска (*.rs;*.toml)' "$out"
expect 'форма поиска: поле содержимого' 'Текст в содержимом' "$out"
expect 'форма поиска: режим шаблона виден' 'Шаблон — выражение (да/нет): нет' "$out"
# `FM-95`: режим переключается из окна клавишей — и форма показывает его до запуска.
out=$(tn 'cmd toggle_search_regex
search
dialog
quit
')
expect 'переключатель режима дошёл до формы' 'Шаблон — выражение (да/нет): да' "$out"
out=$(tn 'search *.rs
wait
key down
dialog
quit
')
expect 'список попаданий листается' '>' "$out"

# Системный буфер (`Инструменты`, десять пунктов TC). Он отдельный от файлового
# буфера операций: `clipboard copy` — про файлы, `clipboard names` — про текст.
fresh clipboard
out=$(tn 'mark *.txt
clipboard names
quit
')
expect 'без системного буфера — честный отказ' 'error: no-clipboard' "$out"
out=$(tnm 'mark *.txt
clipboard names
state
quit
')
expect 'имена отмеченных файлов — по строке' '"clipboard":"apple.txt\nbanana.txt"' "$out"
out=$(tnm 'clipboard target-path
state
quit
')
expect 'путь получателя — вторая панель' "\"clipboard\":\"$RIGHT\"" "$out"
out=$(tnm 'clipboard source-path
state
quit
')
expect 'путь источника — активная панель' "\"clipboard\":\"$LEFT\"" "$out"
out=$(tnm 'mark *.txt
columns copy
state
quit
')
expect 'все колонки: имя, размер, дата через табуляцию' 'apple.txt\t0 Б\t' "$out"
out=$(tnm 'mark *.txt
columns copy-paths
state
quit
')
case "$(uname -s 2>/dev/null || echo unknown)" in
    MINGW*|MSYS*|CYGWIN*)
        # JSON печатает разделитель Windows вторым слешем; проверяем полный путь.
        expect 'все колонки с полными путями' "\"clipboard\":\"$LEFT" "$out"
        ;;
    *)
        expect 'все колонки с полными путями' "\"clipboard\":\"$LEFT/apple.txt\t" "$out"
        ;;
esac
out=$(tnm 'mark *.txt
columns save
columns save-ansi
wait
quit
')
expect 'колонки сохранены в файл' 'ok' "$out"
if [ -f "$LEFT/tn-columns.txt" ]; then
    PASS=$((PASS + 1))
    printf '  ок    файл колонок в Юникоде создан\n'
else
    FAIL=$((FAIL + 1))
    printf '  ФЕЙЛ  файл колонок в Юникоде создан — нет tn-columns.txt\n'
fi
CR=$(tr -cd '\r' <"$LEFT/tn-columns-ansi.txt" | wc -c | tr -d ' ')
expect 'в ANSI-файле колонок переводы строк CRLF' '2' "$CR"
HIGH=$(LC_ALL=C tr -d '\0-\177' <"$LEFT/tn-columns-ansi.txt" | wc -c | tr -d ' ')
expect 'в ANSI-файле нет байтов >127' '0' "$HIGH"

# Диски: `Alt+F1`/`Alt+F2` — список для своей панели, `drives` — тот же список текстом.
fresh drives
out=$(tn 'drives
quit
')
expect 'диски: список начинается с номера 1' '1	' "$out"
out=$(tn 'key alt-f1
screen
quit
')
expect 'диски: Alt+F1 открывает выбор диска' 'Выбор диска' "$out"
out=$(tn 'key alt-f2
key enter
state
quit
')
if printf '%s' "$out" | grep -q "\"right\":{\"path\":\"$RIGHT\""; then
    FAIL=$((FAIL + 1))
    printf '  ФЕЙЛ  диски: Alt+F2 уводит правую панель на выбранный диск — правая панель не двинулась\n'
else
    PASS=$((PASS + 1))
    printf '  ок    диски: Alt+F2 уводит правую панель на выбранный диск\n'
fi

# История `Alt+↓`: короткий список мест и журнал целиком (`Alt+Shift+↓`).
fresh hist
out=$(tn "cd $LEFT/sub
cd $LEFT
cd $RIGHT
history
quit
")
expect 'история: текущий каталог помечен' "* $RIGHT" "$out"
SHORT=$(printf '%s' "$out" | grep -c "^[0-9]*	")
expect 'история: короткий список без повторов' '3' "$SHORT"
out=$(tn "cd $LEFT/sub
cd $LEFT
cd $RIGHT
history all
quit
")
FULL=$(printf '%s' "$out" | grep -c "^[0-9]*	")
expect 'история целиком: журнал с повтором' '4' "$FULL"
out=$(tn "cd $LEFT/sub
cd $LEFT
cd $RIGHT
key alt-down
key 2
state
quit
")
expect 'история: цифра выбирает строку списка' "\"path\":\"$LEFT\"" "$out"

# Занятость файла: на Linux не видна, поэтому проверяется, что она не мешает.
fresh busy
out=$(tn 'cursor 4
copy skip
quit
')
expect 'свободный файл копируется: проверка занятости молчит' 'ok' "$out"

# Эскизы (`Ctrl+Shift+F1`) и быстрый просмотр (`Ctrl+Q`). Фикстура своя: нужен
# настоящий PNG — миниатюру делает декодер, а не наше воображение.
fresh media
# `python3` на Windows — заглушка Microsoft Store и падает с кодом 49; берём
# интерпретатор, который действительно запускается (на Linux это `python3`).
PYTHON=python3
if ! "$PYTHON" -c 'pass' >/dev/null 2>&1; then
    PYTHON=python
fi
"$PYTHON" - "$LEFT/wide.png" "$LEFT/tall.png" <<'PY'
import sys, zlib, struct
def write(path, w, h):
    def chunk(tag, data):
        body = tag + data
        return struct.pack('>I', len(data)) + body + struct.pack('>I', zlib.crc32(body) & 0xffffffff)
    raw = b''.join(b'\x00' + bytes([(x * 5 + y) % 256 for x in range(w * 3)]) for y in range(h))
    png = (b'\x89PNG\r\n\x1a\n'
           + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0))
           + chunk(b'IDAT', zlib.compress(raw))
           + chunk(b'IEND', b''))
    open(path, 'wb').write(png)
write(sys.argv[1], 200, 100)
write(sys.argv[2], 50, 150)
PY
out=$(tn 'cmd view_thumbnails
wait
thumbs
state
quit
')
expect 'режим эскизов включён' '"view":"thumbnails"' "$out"
expect 'миниатюра посчитана декодером' 'PNG 200×100 → 96×48' "$out"
expect 'пропорции второй миниатюры' 'PNG 50×150 → 32×96' "$out"
expect 'не картинка — честный отказ' 'error	' "$out"
out=$(tn 'cmd view_thumbnails
cmd view_thumbnails
state
quit
')
expect 'повторное нажатие возвращает подробный вид' '"view":"detailed"' "$out"
out=$(tn 'quick on
key down
quick wait
quick
quit
')
expect 'быстрый просмотр: каталог или файл' 'kind: ' "$out"
out=$(tn 'quick on
key end
quick wait
quick
quit
')
expect 'быстрый просмотр картинки — карточка' 'PNG 200×100' "$out"
out=$(tn 'quick on
quick off
state
quit
')
expect 'быстрый просмотр выключается' '"quick":{"on":false' "$out"
out=$(tn 'key end
key f3
view
quit
')
expect 'картинка в F3 — карточка формата, а не hex' 'PNG 200×100' "$out"
expect 'картинка в F3: подвал говорит про окно' '· картинка: показана в окне' "$out"
out=$(tn 'key end
key f3
state
quit
')
expect 'картинка в F3 видна в состоянии' '"image":"PNG 200×100"' "$out"

# Аудит захода 34: правка не теряет буфер при открытии другого файла (A),
# «только чтение» закрыто на всех дверях (C), переход к строке не съезжает (E),
# клавиши окна не командуют панелью под ним (H, I).
printf 'one\n' >"$LEFT/first.txt"
printf 'two\n' >"$LEFT/second.txt"
out=$(tn 'edit open '$LEFT'/first.txt
edit type X
edit open '$LEFT'/second.txt
state
answer cancel
state
quit
')
expect 'открытие другого файла спрашивает' 'question: Открыть другой файл?' "$out"
expect 'вопрос об открытии — тот же вид, что у закрытия' '"kind":"confirm-editor-save"' "$out"
expect 'после «Отмены» правится прежний файл' '"path":"'$LEFT'/first.txt"' "$out"
expect 'правка не потеряна' '"dirty":true' "$out"
expect 'второй файл не тронут' 'two' "$(cat "$LEFT/second.txt")"
out=$(tn 'edit open '$LEFT'/first.txt
edit type X
edit open '$LEFT'/second.txt
answer discard
state
quit
')
expect 'после «Не сохранять» открыт новый файл' '"path":"'$LEFT'/second.txt"' "$out"
expect 'первый файл остался на диске прежним' 'one' "$(cat "$LEFT/first.txt")"

printf 'ro\n' >"$LEFT/ro.txt"
out=$(tn 'edit open '$LEFT'/ro.txt
editor readonly on
edit type Q
editor transform upper
key enter
key ctrl-z
state
quit
')
expect 'набор в «только чтение» — отказ' 'error: read-only' "$out"
expect '«только чтение» не оставляет «изменён»' '"dirty":false' "$out"

# Строки с единицы: 40 коротких строк, переход к 30-й не должен встать на 29-ю.
for number in $(seq 1 40); do printf 'line %s\n' "$number"; done >"$LEFT/numbered.txt"
out=$(tn 'view open '$LEFT'/numbered.txt
view goto 30
view
quit
')
expect 'переход ставит ту строку, что просили' '30  line 30' "$out"


out=$(tn 'edit open '$LEFT'/ro.txt
key f7
state
key ctrl-b
state
quit
')
expect 'диалог панели из окна правки не открывается' 'error: window-open: create_dir' "$out"
expect 'никакого «Нового каталога» нет' '"dialog":null' "$out"
expect 'Ctrl+B без скобки остаётся у окна' 'error: no-bracket' "$out"
expect '«ветка» панели не включилась' '"branch":false' "$out"

# Свободное место тома (FM-12): после ответа потока оно и в `state`, и в `status`.
out=$({ printf 'wait\nstate\n'; sleep 0.1; printf 'status\nstate\nquit\n'; } | "$BIN" --left "$LEFT" --right "$RIGHT" 2>&1)
expect 'свободное место: приписка в status' ' · free ' "$out"
expect_not 'свободное место: ноль не подставляется' '"free":0' "$out"


# Бумага и чтение: состояние общее для F3/F4, а выход восстанавливает прежний перенос (FM-50).
fresh text-paper
printf 'first\nsecond\n' >"$LEFT/reading.txt"
out=$(tn 'view open '$LEFT'/reading.txt
view paper dark
state
view reading on
state
view reading off
state
view paper system
state
quit
')
expect 'бумага видна в state' '"paper":"dark"' "$out"
expect 'режим чтения включает перенос' '"reading_mode":true' "$out"
expect 'выход из чтения возвращает перенос' '"reading_mode":false' "$out"
expect 'бумага возвращается к System' '"paper":"system"' "$out"

printf '\nитог: %s ок, %s провалов\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
