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

# Заход 68: диапазон `Shift+↓` живёт до первого постороннего действия.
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
expect 'диалог атрибутов открывается' '"kind":"attributes"' "$out"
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
expect 'раздел «Наше»: отмена' 'Отменить' "$out"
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
# Заход 3: вид панели, отметки, суммы, разбиение, права, ярлык.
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
out=$(tn "filter list.sfv
cursor 2
cmd checksums_verify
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
expect 'права: диалог с текущими правами' 'Атрибуты: ' "$out"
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
# --- Заход 6: сравнение каталогов, выделение в файл, командная строка -------
fresh compare
: >"$RIGHT/apple.txt"
out=$(tn 'key shift-f2
state
quit
')
expect 'сравнение каталогов открывает отчёт' '"title":"Сравнить каталоги"' "$out"
expect 'сравнение показывает расхождение' 'weight' "$out"
out=$(tn 'cmd compare_dirs_recursive
state
quit
')
expect 'сравнение с подкаталогами' 'Сравнить каталоги (с подкаталогами)' "$out"
out=$(tn 'key shift-f2
quit
' | sed -n 1p)
expect 'сравнение — вопрос с отчётом' 'question: Сравнить каталоги' "$out"

fresh save-selection
out=$(tn 'mark apple.txt
cmd save_selection_file
quit
')
expect 'выделение сохраняется в файл' 'ok' "$out"
expect 'файл выделения появился' 'apple.txt' "$(cat "$LEFT/tn-selection.txt" 2>/dev/null)"
out=$(tn 'unmark all
cmd load_selection_file
state
quit
')
expect 'выделение читается из файла' '"marks":{"count":1' "$out"
# Юникод-вариант уже лежит в том же файле, и перезапись запрещена намеренно:
# чужой файл не затираем (`saving_selection_refuses_to_replace_an_existing_user_file`).
out=$(tn 'mark apple.txt
cmd save_selection_file_ansi
quit
')
expect 'ANSI поверх старого файла — честный отказ' 'already-exists' "$out"
rm -f "$LEFT/tn-selection.txt"
out=$(tn 'mark apple.txt
cmd save_selection_file_ansi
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
expect 'поиск по маске видит подкаталоги' '"mask":"*.rs","content":"","subdirs":true,"hits":1' "$out"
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
expect 'итог поиска в состоянии' '"content":"needle","subdirs":true,"hits":1' "$out"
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
expect 'форма поиска: три поля' 'Маска (*.rs;*.toml)' "$out"
expect 'форма поиска: поле содержимого' 'Текст в содержимом' "$out"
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
expect 'все колонки: имя, размер, дата через табуляцию' 'apple.txt\t0 B\t' "$out"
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
expect 'картинка в F3: подвал говорит про окно' '-- картинка: показана в окне' "$out"
out=$(tn 'key end
key f3
state
quit
')
expect 'картинка в F3 видна в состоянии' '"image":"PNG 200×100"' "$out"

printf '\nитог: %s ок, %s провалов\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
