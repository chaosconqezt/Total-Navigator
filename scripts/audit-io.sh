#!/usr/bin/env bash
# Аудит I24: работа с файлами не идёт в потоке интерфейса.
#
# Что проверяется жёстко (падение = регресс):
#   * в главном потоке нет ни одного файлового вызова по данным пользователя:
#     ни чтения каталогов, ни открытия/записи/переименования/удаления файлов.
#   Разрешено только то, что не является работой с файлами: чтение команд из stdin,
#   вывод в stdout, загрузка самого бинаря с библиотеками при старте процесса
#   и собственный файл настроек (см. ниже).
#
# Настройки — названное исключение: `keys.conf` читается один раз при старте и
# пишется атомарно по явному действию (I10), это не работа с данными пользователя.
# Исключение ровно одно и по пути: любой другой файл в главном потоке — провал.
#
# Проверяются два потока-работника: копия (`tn-jobs`) и чтение каталогов (`tn-scans`).
#
# Что НЕ считается данными пользователя (поимённо, см. `SYSTEM_NOISE` ниже):
# stdin/stdout/stderr, загрузчик и библиотеки, системные базы libc
# (`/usr/share/locale`, `/usr/share/zoneinfo`, `/usr/share/i18n`), `/etc`, `/proc`,
# `/sys`, `/dev` и свой конфиг. На живой машине первым делом всплывает
# `/usr/share/locale/locale.alias` — его читает glibc (`setlocale`), а не наш код:
# перенести этот вызов «в поток» нельзя. Такие исключения печатаются в итоге.
#
# Использование:
#   scripts/audit-io.sh                 # собрать tn-tui и проверить его
#   scripts/audit-io.sh путь/к/tn-tui   # проверить готовый бинарь
#   TN_BIN=... scripts/audit-io.sh      # то же через переменную
#   TN_AUDIT_LOG=audit.log scripts/audit-io.sh   # разобрать сохранённый лог (strace не нужен)
#   TN_AUDIT_KEEP=1 scripts/audit-io.sh          # оставить каталог прогона с логом
#
# Коды возврата: 0 — ок, 1 — нарушение, 2 — проверить нечем (нет бинаря),
# 3 — пропущено (нет strace). Пропуск — не «ок»: он печатается явно.
set -u

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT" || exit 2

WORK="$(mktemp -d)" || exit 2
# Конфиг-путь обязан быть абсолютным; `TMPDIR` у `mktemp` может быть задан относительно.
WORK="$(CDPATH= cd -- "$WORK" && pwd)" || exit 2
# `TN_AUDIT_KEEP=1` оставляет каталог прогона: по нему видно, ПОЧЕМУ фильтр ругается,
# и это можно прислать вместо пересказа.
if [ "${TN_AUDIT_KEEP:-0}" = 1 ]; then
    echo "лог и файлы прогона останутся в: $WORK"
    trap - EXIT
else
    trap 'rm -rf "$WORK"' EXIT
fi
SRC="${TN_AUDIT_SRC:-$WORK/src}"
DST="${TN_AUDIT_DST:-$WORK/dst}"
mkdir -p "$SRC" "$DST"
for index in 1 2 3 4 5; do
    head -c 200000 /dev/urandom > "$SRC/big$index.bin"
done

# Что фильтр НЕ считает работой с данными пользователя (и почему):
#   * stdin/stdout/stderr — это не файлы человека;
#   * /lib, /usr/lib, *.so — загрузка самого бинаря и библиотек;
#   * /usr/share/locale, /usr/share/zoneinfo, /usr/share/i18n — системные базы,
#     которые читает libc (`setlocale`), а не наш код: на живой машине первый такой
#     вызов — `openat("/usr/share/locale/locale.alias")`, и перенести его «в поток»
#     нельзя, его делает glibc;
#   * /etc, /proc, /sys, /dev — окружение процесса.
# Всё остальное, что открыто в главном потоке, — провал. Отдельно и поимённо
# исключён только свой конфиг (ниже).
SYSTEM_NOISE='read\(0,|write\(1,|write\(2,|/lib/|/usr/lib|/usr/share/locale|/usr/share/zoneinfo|/usr/share/i18n|/etc/|/proc/|/sys/|/dev/|\.so'

printf 'mark *.bin\ncopy\nwait\nquit\n' > "$WORK/session.script"

# Настройки живут в своём каталоге: настоящий конфиг человека прогон не трогает.
export TN_CONFIG_DIR="$WORK/config"

# Разбор лога вынесен в функцию: его можно прогнать и на живом прогоне, и на
# сохранённом логе (`TN_AUDIT_LOG=… `) — тогда фильтр проверяется без strace.
analyse() { # analyse <путь к логу>
    log="$1"

    # Самопроверка фильтра: подложенное нарушение обязано ловиться, иначе аудит —
    # не механизм, а пожелание.
    PLANTED="$(printf '1 openat(AT_FDCWD, "%s/big1.bin", O_RDONLY) = 3\n' "$SRC" \
        | grep -vE "$SYSTEM_NOISE" \
        | grep -E "$SRC|$DST|O_DIRECTORY|openat|unlink|rename|mkdir|statx" || true)"
    if [ -z "$PLANTED" ]; then
        echo "ПРОВАЛ: фильтр аудита не замечает нарушение — проверять нечем" >&2
        return 2
    fi

    MAIN="$(head -1 "$log" | cut -d' ' -f1)"
    if [ -z "$MAIN" ]; then
        echo "в логе нет вызовов — проверять нечего" >&2
        return 2
    fi

    # Всё, что главный поток делает с данными пользователя, — провал.
    OFFENDERS="$(grep "^$MAIN " "$log" \
        | grep -vE "$SYSTEM_NOISE" \
        | grep -vF "$TN_CONFIG_DIR" \
        | grep -E "$SRC|$DST|O_DIRECTORY|openat|unlink|rename|mkdir|statx" \
        || true)"
    if [ -n "$OFFENDERS" ]; then
        echo "ПРОВАЛ: файловые вызовы остались в потоке интерфейса:" >&2
        echo "$OFFENDERS" | head -20 >&2
        return 1
    fi

    # Исключения не прячутся: печатаем, что именно главный поток читал из системного.
    SYSTEM_READS="$(grep "^$MAIN " "$log" | grep -E "$SYSTEM_NOISE" \
        | grep -oE '"/[^"]+"' | grep -vE '^"/(proc|sys|dev)/' | sort -u | head -5 | tr '\n' ' ')"
    if [ -n "$SYSTEM_READS" ]; then
        echo "исключено поимённо (системные данные, не данные пользователя): $SYSTEM_READS"
    fi
    echo "ок: в главном потоке файловых вызовов нет"

    # Работники, наоборот, обязаны быть теми, кто работает с диском.
    COPY_READS="$(grep -vE "^$MAIN " "$log" | grep -c "$SRC/big" || true)"
    COPY_WRITES="$(grep -vE "^$MAIN " "$log" | grep -c "\.tn-part-" || true)"
    SCANS="$(grep -vE "^$MAIN " "$log" | grep -cE "O_DIRECTORY" || true)"
    [ "$COPY_READS" -gt 0 ] || { echo "ПРОВАЛ: копия не читает источник ни в одном потоке" >&2; return 1; }
    [ "$COPY_WRITES" -gt 0 ] || { echo "ПРОВАЛ: копия не пишет временный файл ни в одном потоке" >&2; return 1; }
    [ "$SCANS" -gt 0 ] || { echo "ПРОВАЛ: файловый обход не зафиксирован ни в одном рабочем потоке" >&2; return 1; }
    echo "ок: копия в рабочем потоке (чтений источника: $COPY_READS, временных имён: $COPY_WRITES)"
    echo "ок: каталоги читает поток чтения (openat O_DIRECTORY: $SCANS)"
    return 0
}

# Разбор готового лога: ни strace, ни cargo не нужны — только файл.
if [ -n "${TN_AUDIT_LOG:-}" ]; then
    case "$TN_AUDIT_LOG" in /*) ;; *) TN_AUDIT_LOG="$PWD/$TN_AUDIT_LOG" ;; esac
    if [ ! -r "$TN_AUDIT_LOG" ]; then
        echo "нет лога: $TN_AUDIT_LOG" >&2
        exit 2
    fi
    echo "разбор готового лога: $TN_AUDIT_LOG"
    analyse "$TN_AUDIT_LOG" || exit $?
    echo "ответы сессии: (нет — лог принесён снаружи)"
    exit 0
fi

# `openat2`/`stat`/`lstat`/`access`/`readlinkat` добавлены не для красоты: новые ядра
# и свежие libc ходят в файлы именно ими, и без них нарушение в главном потоке
# просто не попало бы в лог.
if ! command -v strace >/dev/null 2>&1; then
    cat >&2 <<'EOF'
аудит I24 пропущен: нет strace — файловые вызовы проверить нечем.
  Arch / Manjaro / EndeavourOS:  sudo pacman -S strace
  Debian / Ubuntu:               sudo apt-get install -y strace
  Fedora:                        sudo dnf install strace
  openSUSE:                      sudo zypper install strace
EOF
    exit 3
fi

# Бинарь ищем сами через cargo: путь к target не угадываем и не хардкодим,
# иначе скрипт работает только в том каталоге, где его писали.
BIN="${1:-${TN_BIN:-}}"
if [ -z "$BIN" ]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "нет cargo в PATH и не передан путь к tn-tui" >&2
        exit 2
    fi
    BIN=$(cargo build -q -p tn-tui --message-format=json-render-diagnostics 2>/dev/null \
        | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | grep -E '/tn-tui$' | tail -1)
fi
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "нет бинаря: ${BIN:-<пусто>} (соберите: cargo build -p tn-tui)" >&2
    exit 2
fi
echo "аудит: $BIN"

strace -f \
    -e trace=openat,openat2,open,stat,lstat,statx,newfstatat,access,faccessat,faccessat2,readlinkat,unlink,unlinkat,rename,renameat,renameat2,mkdir,mkdirat,read,write \
    -o "$WORK/audit.log" "$BIN" --left "$SRC" --right "$DST" < "$WORK/session.script" > "$WORK/out.txt" 2>&1

analyse "$WORK/audit.log" || exit $?

echo "ответы сессии:"
grep -vE '^\.$' "$WORK/out.txt" | head -10
