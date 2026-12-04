//! **У двери протокола есть вход из окна — или названо, почему нет.**
//!
//! Повод — заход 136. `I16` говорит: фича сначала наблюдаема протоколом, потом рисуется;
//! «дверь есть, окна нет» — незакрытая дыра рендера, а не «сделано». Заходы 134–135 добавили
//! двери `snapshot` (девять подкоманд) и `search regex` — и ни одна из них не была достижима
//! из окна. Поймать это было нечем: сторожа `docs.rs` следят только за тем, что каждая дверь
//! **описана** (`HEADLESS.md`) и каждая привязка записана (`KEYS.md`). Описанная, но не
//! нажимаемая дверь проходила все проверки.
//!
//! Правило, которое здесь стережётся, узкое и проверяемое:
//!
//! 1. у каждой команды `KEEP` **есть клавиша** — вход из окна и из TUI одновременно
//!    (`press_in`/`press_global` идут одним `dispatch`, поэтому одно покрывает другое);
//! 2. у каждой команды `KEEP` **есть пункт меню** — главного или оконного, чтобы её видели
//!    и глазами, а не только пальцами;
//! 3. список `KEEP` не пуст и не раздут: это ответ на вопрос «что мы обещали зеркалить».
//!
//! Почему именно эти имена и почему список закрыт — в комментарии к `KEEP`. Отдельные двери
//! (`snapshot take`, `search regex on`) — подкоманды, у них вход не клавиша, а команда
//! `dir_snapshot`/`toggle_search_regex`; проверяется команда, потому что именно она — то, что
//! нажимает человек.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Корень репозитория: тест живёт в `crates/tn-tui/tests`.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("корень репозитория находится")
}

fn read(relative: &str) -> String {
    let path = root().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{} читается: {error}", path.display()))
}

/// **Двери, которые заход 136 обязан был довести до окна.**
///
/// Список закрыт намеренно: это не «все команды», а долг за конкретные заходы. Команда,
/// добавленная здесь, обязана иметь и клавишу, и пункт меню. Если вход из окна
/// невозможен по природе (дверь только для агента — `wait`, `job`, `spoken`),
/// её здесь быть не должно: такие двери описываются в `HEADLESS.md`, а не тут.
///
/// * `ToggleSearchRegex` — `search regex on|off` (`FM-67`): режим шаблона в форме поиска.
/// * `ToggleReplaceRegex` — `edit replace-regex` (`FM-67`): режим окна замены в правке.
/// * `DirSnapshot` — `snapshot take` + `snapshot compare` (`FM-71`): снимок каталога.
/// * `CycleVerify` — `verify off|size|crc32|sha256` (`FM-60`): проверка копии после записи.
///
/// Заход 137 добавил пять, найденных сверкой **всех** 76 дверей: у `trash-list`,
/// `parts`, `recovery` и `dupes` не было даже `Command` — человек за окном не мог
/// ни увидеть их, ни нажать, хотя `F8` тихо кладёт файлы в корзину.
const KEEP: &[(&str, &str)] = &[
    ("toggle_search_regex", "FM-67: search regex on|off"),
    ("toggle_replace_regex", "FM-67: edit replace-regex"),
    ("dir_snapshot", "FM-71: snapshot take/compare"),
    ("cycle_verify", "FM-60: verify off|size|crc32|sha256"),
    // Сверка всех 76 дверей (заход 137): у этих пяти не было даже `Command`.
    ("trash_list", "FM-92: trash-list"),
    ("leftover_parts", "FM-62: parts"),
    ("recovery", "FM-62: recovery"),
    ("find_duplicates", "FM-61: dupes"),
    ("directory_tree", "FM-35: дерево каталогов, Ctrl+F8"),
];

fn command_source() -> String {
    read("crates/tn-core/src/command.rs")
}

/// **Имя варианта → его `id`** — то, чем команду зовут протокол, конфиг и `KEEP`.
///
/// Разбор важен: `bind("ctrl-alt-s", Command::ToggleSearchRegex)` даёт **имя**, а в
/// `KEEP` записан **`id`** (`toggle_search_regex`). Сверять их напрямую — значит получить
/// сторож, который краснеет на здоровом коде: первая редакция этого теста именно так и
/// делала, и поймал её не компилятор, а прогон на python по тем же данным.
fn id_of() -> std::collections::BTreeMap<String, String> {
    let source = command_source();
    let mut out = std::collections::BTreeMap::new();
    for (at, pattern) in source.match_indices("Command::") {
        let rest = &source[at + pattern.len()..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        // `Command::X => "x"` — отображение объявлено рядом с реестром.
        let after = rest[name.len()..].trim_start();
        if let Some(arrow) = after.strip_prefix("=>") {
            let arrow = arrow.trim_start();
            if let Some(quoted) = arrow.strip_prefix('"')
                && let Some(close) = quoted.find('"')
                && close > 0
            {
                out.insert(name, quoted[..close].to_string());
            }
        }
    }
    out
}

/// Аккорды из карты клавиш по умолчанию — `id` команды, а не имя варианта.
fn default_bindings() -> Vec<(String, String)> {
    let source = read("crates/tn-core/src/keys.rs");
    let ids = id_of();
    let mut out = Vec::new();
    for line in source.lines() {
        let Some(rest) = line.trim().strip_prefix("bind(\"") else {
            continue;
        };
        let Some(close) = rest.find('"') else {
            continue;
        };
        let chord = &rest[..close];
        let Some(command) = rest.split("Command::").nth(1) else {
            continue;
        };
        let name: String = command
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if let Some(id) = ids.get(&name) {
            out.push((chord.to_string(), id.clone()));
        }
    }
    out
}

/// Идентификаторы команд, на которые есть хотя бы один аккорд в карте по умолчанию.
fn bound_commands() -> BTreeSet<String> {
    default_bindings().into_iter().map(|(_, id)| id).collect()
}

/// Команды главного меню — их `id` (`MenuEntry::Item(Command::X)` → `"x"`).
fn menu_commands() -> BTreeSet<String> {
    let source = read("crates/tn-core/src/menu.rs");
    let ids = id_of();
    source
        .match_indices("MenuEntry::Item(Command::")
        .filter_map(|(at, pattern)| {
            let rest = &source[at + pattern.len()..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            ids.get(&name).cloned()
        })
        .collect()
}

/// Команды, которые нажимает меню окон (`winmenu`): пункт `Key`/`Toggle` называет аккорд,
/// аккорд — команду. Окно текста и протокол жмут одну и ту же дверь, поэтому пункт меню окна
/// даёт вход и там, и там.
fn window_menu_commands() -> BTreeSet<String> {
    let source = read("crates/tn-core/src/winmenu.rs");
    let chords: BTreeSet<&str> = source
        .match_indices("chord: \"")
        .filter_map(|(at, pattern)| {
            let rest = &source[at + pattern.len()..];
            let chord = rest.split('"').next()?;
            if chord.is_empty() { None } else { Some(chord) }
        })
        .collect();
    let bindings = default_bindings();
    chords
        .into_iter()
        .filter_map(|chord| {
            bindings
                .iter()
                .find(|(known, _)| known == chord)
                .map(|(_, id)| id.clone())
        })
        .collect()
}

/// **Главное правило: каждой обещанной двери — клавиша и пункт меню.**
///
/// Клавиша — вход руками (окно и TUI идут одним `dispatch`); пункт меню — то, что видно
/// глазами. Двери без одного из двух — это и есть «протокол-онли», из-за которого окно
/// отставало от TUI молча.
#[test]
fn every_promised_door_is_reachable_from_the_window() {
    assert!(!KEEP.is_empty(), "список обещанных дверей пуст — правило охраняет пустоту");
    let ids: BTreeSet<&str> = KEEP.iter().map(|(id, _)| *id).collect();
    let known = command_source();
    for id in &ids {
        assert!(
            known.contains(&format!("\"{id}\"")),
            "в `KEEP` названа команда `{id}`, которой нет в реестре (`command.rs`)"
        );
    }

    let bound = bound_commands();
    let menu = menu_commands();
    let window = window_menu_commands();
    let mut problems: Vec<String> = Vec::new();
    for (id, why) in KEEP {
        let has_key = bound.contains(*id);
        let in_menu = menu.contains(*id);
        let in_window_menu = window.contains(*id);
        match (has_key, in_menu || in_window_menu) {
            (true, true) => {}
            (false, true) => problems.push(format!(
                "`{id}` ({why}): пункт меню есть, клавиши нет — нажать нечем"
            )),
            (true, false) => problems.push(format!(
                "`{id}` ({why}): клавиша есть, пункта меню нет — глазами не видно"
            )),
            (false, false) => problems.push(format!(
                "`{id}` ({why}): ни клавиши, ни пункта меню — дверь только для протокола (I16)"
            )),
        }
    }
    assert!(
        problems.is_empty(),
        "двери обещаны окну, а входа нет:\n{}\n\
         По I16 «дверь есть, окна нет» — незакрытая дыра рендера, а не «сделано».\n\
         Вход — это клавиша (`keys.rs`) **и** пункт меню (`menu.rs` или `winmenu.rs`):\n\
         клавиша не помогает тому, кто ищет функцию глазами, а меню — тому, кто не знает клавиши.",
        problems.join("\n")
    );
}

/// **Расхождение, которое правило не ловит, названо.** Одна привязка — одна команда: если
/// аккорд встречается дважды, второй молча проиграет (`command_for` отдаёт первый).
#[test]
fn the_default_key_map_does_not_bind_one_chord_twice() {
    let mut seen: std::collections::BTreeMap<String, String> = Default::default();
    let mut duplicates = Vec::new();
    for (chord, id) in default_bindings() {
        if let Some(previous) = seen.insert(chord.clone(), id.clone()) {
            duplicates.push(format!("{chord}: {previous} и {id}"));
        }
    }
    assert!(
        duplicates.is_empty(),
        "один аккорд на две команды — вторая не сработает:\n{}",
        duplicates.join("\n")
    );
}

/// **Дверь, у которой нет ни `Command`, ни места в списке «только чтение» — красный тест.**
///
/// Это тот сторож, которого не хватало: `KEEP` выше — список, написанный руками, и новая
/// дверь в него не попадёт. Заходы 134–135 протащили пять таких дверей именно так: сторож
/// молчал, потому что его список не знал о них.
///
/// ## Почему не «у каждой двери есть `Command`»
///
/// Дверь не обязана иметь команду. Часть дверей — **чтение состояния** (`dialog`, `screen`,
/// `state`, `status`, `stats`, `bottombar`, `colors`, `frame`): команда «покажи мне JSON»
/// человеку в меню не нужна, у него есть глаза. Часть — **вторая форма** уже существующего
/// действия (`delete` и есть `F8`, `mkdir` — `F7`, `rename` — `F6`).
///
/// Поэтому правило: дверь либо имеет `Command` (и её дальше держит `KEEP`), либо названа
/// в `READ_ONLY` с причиной. Новый экран без команды обязан попасть в один из двух списков
/// — и это уже проверяется, а не помнится.
const READ_ONLY: &[(&str, &str)] = &[
    ("answer", "ответ на диалог кнопкой"),
    ("bottombar", "нижняя строка клавиш"),
    ("cd", "переход по пути; в окне — набор в шапке панели"),
    ("clean-parts", "уборка остатков; в окне — `Command::CleanParts`"),
    ("click", "клик мышью: событие ввода"),
    ("cmdline", "командная строка: ввод `>` у окна, запуск — `enter`"),
    ("colors", "палитра HEX редактора"),
    ("copy", "копирование в буфер; в окне — `Ctrl+C`"),
    ("cursor", "позиция курсора"),
    ("date", "дата строки свойств"),
    ("delete", "удаление; в окне — `F8` и диалог подтверждения"),
    ("dialog", "открытый диалог как текст"),
    ("dupes", "запуск поиска одинаковых; в окне — `Command::FindDuplicates`"),
    ("dupes-remove", "удаление по отчёту дубликатов остановлено намеренно"),
    ("edit", "правка текста подкомандами; в окне — `F4`"),
    ("editor", "окно правки подкомандами; в окне — `F4`"),
    ("field", "фокус поля формы"),
    ("filter", "быстрый фильтр"),
    ("frame", "окно в рамке фиксированной ширины"),
    ("hidden", "скрыть неактивную панель"),
    ("history-list", "история каталогов списком; в окне — `Command::HistoryList`"),
    ("job", "отмена задачи по номеру"),
    ("key", "нажатие клавиши: это и есть дверь окна"),
    ("keys", "экран настройки клавиш: чтение и запись по подкомандам"),
    ("menu", "меню как данные"),
    ("mkdir", "новый каталог; в окне — `F7` и форма имени"),
    ("move", "перенос; в окне — `F6` после отметки"),
    ("palette", "палитра команд: чтение и запуск по подкомандам"),
    ("panel", "активная панель"),
    ("paper", "бумага окна; в окне — пункт «Вид»"),
    ("parts", "остатки операций текстом; в окне — `Command::LeftoverParts`"),
    ("paste", "вставка; в окне — `Command::Paste`"),
    ("pause", "приостановить очередь"),
    ("poll", "опросить каталоги: окно делает это каждый кадр"),
    ("quick", "быстрый просмотр; в окне — `Ctrl+Q`"),
    ("quit", "выход; в окне — закрыть окно"),
    ("recolor", "замена HEX-цвета в редакторе"),
    ("recovery", "журнал аварии подкомандами; в окне — `Command::Recovery`"),
    ("rename", "переименование; в окне — `F6` и форма имени"),
    ("resume", "продолжить очередь"),
    ("rows", "высота окна в строках"),
    ("screen", "экран панелей текстом"),
    ("scroll", "доля прокрутки панели"),
    ("search", "форма и подкоманды поиска; в окне — `Command::SearchFiles`"),
    ("snapshot", "снимок каталога подкомандами; в окне — `Command::DirSnapshot`"),
    ("sort", "сортировка по имени"),
    ("sort-column", "выбор колонки сортировки"),
    ("spoken", "текст для диктора"),
    ("state", "состояние машиной"),
    ("stats", "счётчики"),
    ("status", "короткая строка состояния"),
    ("terminal", "открыть терминал; в окне — `Command::OpenTerminalHere`"),
    ("toggle", "галочка строки свойств"),
    ("touch", "новый файл; в окне — `Shift+F4`"),
    ("tree", "дерево каталогов: включение, выделение, раскрытие; в окне — `Command::DirectoryTree` и мышь"),
    ("trash-list", "корзина списком; в окне — `Command::TrashList`"),
    ("trash-restore", "возврат из корзины; в окне — `PickAction::TrashRestore`"),
    ("type", "набор в активное поле"),
    ("unfilter", "снять фильтр"),
    ("verify", "режим проверки; в окне — `Command::CycleVerify`"),
    ("view", "просмотр подкомандами; в окне — `F3`"),
    ("wait", "дождаться задач: у человека окно ждёт само"),
    ("wheel", "колесо мыши: событие ввода"),
];

#[test]
fn every_door_has_a_command_or_is_declared_read_only() {
    let mut sources: Vec<std::path::PathBuf> = Vec::new();
    let mut stack = vec![root().join("crates/tn-tui/src")];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            for child in std::fs::read_dir(&path).unwrap() {
                stack.push(child.unwrap().path());
            }
            continue;
        }
        if path.extension().is_some_and(|ext| ext == "rs") {
            sources.push(path);
        }
    }

    // Имена дверей: восемь пробелов, один литерал **или несколько через `|`**
    // (`"mark" | "unmark" => {`) — иначе вторая дверь пары не проверяется вовсе.
    let mut doors: BTreeSet<String> = BTreeSet::new();
    let mut branches: Vec<(Vec<String>, String)> = Vec::new(); // имена ветки и её тело
    for path in &sources {
        let text = fs::read_to_string(path).unwrap_or_default();
        let mut current: Option<(Vec<String>, Vec<String>)> = None;
        let mut inside_match = false;
        for line in text.lines() {
            let trimmed = line.trim_start();
            // Внешний `match command {` — тот, что на отступе четыре; у него ветки на восемь.
            if trimmed == "match command {" {
                inside_match = true;
                continue;
            }
            if !inside_match {
                continue;
            }
            // Закрытие внешнего `match`: `}` ровно на отступе четыре (ветки — на восемь).
            if line == "    }" {
                if let Some((names, body)) = current.take() {
                    branches.push((names, body.join("\n")));
                }
                inside_match = false;
                continue;
            }
            let indent = line.len() - trimmed.len();
            // Новая ветка — ровно восемь пробелов (подкоманды глубже — их тело принадлежит ветке).
            if indent == 8 && trimmed.contains("=>") {
                if let Some((names, body)) = current.take() {
                    branches.push((names, body.join("\n")));
                }
                let arms = trimmed.split("=>").next().unwrap_or("");
                let names: Vec<String> = arms
                    .split('|')
                    .filter_map(|part| {
                        part.trim()
                            .strip_prefix('"')
                            .and_then(|p| p.strip_suffix('"'))
                            .filter(|name| {
                                !name.is_empty()
                                    && name.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                            })
                            .map(str::to_string)
                    })
                    .collect();
                let body = trimmed.split_once("=>").map(|(_, rest)| vec![rest.to_string()]);
                current = Some((names, body.unwrap_or_default()));
                continue;
            }
            if let Some((_, body)) = &mut current {
                body.push(line.to_string());
            }
        }
        if let Some((names, body)) = current.take() {
            branches.push((names, body.join("\n")));
        }
    }
    for (names, _) in &branches {
        for name in names {
            doors.insert(name.clone());
        }
    }
    assert!(
        doors.len() > 70,
        "разбор дверей сломался: нашлось {} — ожидалось больше семидесяти",
        doors.len()
    );

    // Двери, у которых в теле есть `Command`: их дальше держит `KEEP`.
    let with_command: BTreeSet<String> = branches
        .iter()
        .filter(|(_, body)| body.contains("Command::"))
        .flat_map(|(names, _)| names.iter().cloned())
        .collect();

    let explained: BTreeSet<&str> = READ_ONLY.iter().map(|(door, _)| *door).collect();

    // Запись без двери — ложь: список говорит «этой дороге объяснение», а дороги нет.
    // Так список гниёт: дверь переименовали, запись осталась, и сторож спит.
    let ghosts: Vec<&str> = READ_ONLY
        .iter()
        .map(|(door, _)| *door)
        .filter(|door| !doors.contains(*door))
        .collect();
    assert!(
        ghosts.is_empty(),
        "в `READ_ONLY` есть записи о дверях, которых нет: {ghosts:?}\n\
         Либо дверь переименовали — поправьте запись, либо её удалили — уберите строку."
    );

    // У двери есть `Command` и запись в `READ_ONLY` — противоречие: `READ_ONLY` значит
    // «окну эта дверь не нужна», а `Command` значит «нужна».
    let both: Vec<&str> = READ_ONLY
        .iter()
        .map(|(door, _)| *door)
        .filter(|door| with_command.contains(*door))
        .collect();
    assert!(
        both.is_empty(),
        "у этих дверей ЕСТЬ `Command`, но они записаны в `READ_ONLY`: {both:?}\n\
         `READ_ONLY` — для дверей без команды. Уберите строку: дверь уже держит `KEEP`."
    );
    let mut unexplained: Vec<&String> = doors
        .iter()
        .filter(|door| !with_command.contains(*door) && !explained.contains(door.as_str()))
        .collect();
    unexplained.sort();
    // **Третья проверка — самая важная.** Причина вида «в окне — `Command::Paste`» — это
    // обещание, а не отписка. Оно проверяется здесь, иначе `READ_ONLY` станет отговоркой:
    // напиши «в окне — `Command::Чтототам`», и сторож спит дальше.
    //
    // Обещание держится на трёх вещах, и все три проверяемы текстом:
    //   1. команда существует (`command.rs`) — иначе это опечатка, а не вход;
    //   2. команда разбирается (`dispatch.rs`) — иначе пункт меню нажимается в пустоту;
    //   3. у неё есть **хотя бы один** вход из окна: клавиша (`keys.rs`) или пункт меню.
    //
    // Про «хотя бы один»: `CleanParts` и `OpenTerminalHere` живут только в меню — и это
    // законный вход, меню тоже нажимается. Требовать оба значило бы держать тест красным
    // на здоровом коде, а такой тест выключают первым.
    let keys = read("crates/tn-core/src/keys.rs");
    let menu = read("crates/tn-core/src/menu.rs");
    let dispatch = read("crates/tn-shell/src/dispatch.rs");
    let commands = read("crates/tn-core/src/command.rs");
    let mut broken: Vec<String> = Vec::new();
    for (door, reason) in READ_ONLY {
        for named in reason
            .split("`Command::")
            .skip(1)
            .filter_map(|tail| tail.split('`').next())
            .filter(|named| !named.is_empty())
        {
            let spelled = format!("Command::{named}");
            let mut missing: Vec<&str> = Vec::new();
            if !commands.contains(&spelled) {
                missing.push("нет такой команды в `command.rs`");
            } else {
                if !dispatch.contains(&format!("{spelled} =>")) {
                    missing.push("не разбирается в `dispatch.rs`");
                }
                // Внимание: искать в `menu.rs` просто `Command::X` нельзя — там есть
                // функция подписей `Command::X => "…"`, и она упоминает **каждую** команду.
                // Такая проверка проходила бы всегда. Пункт меню — это `MenuEntry::Item`.
                let bound = keys
                    .lines()
                    .any(|line| line.contains("bind(") && line.contains(&spelled));
                let listed = menu.contains(&format!("MenuEntry::Item({spelled})"));
                if !bound && !listed {
                    missing.push("нет ни клавиши, ни пункта меню");
                }
            }
            if !missing.is_empty() {
                broken.push(format!("дверь `{door}` → `{spelled}`: {}", missing.join(", ")));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "обещания «в окне — эта команда» не выполняются:\n  {}\n\
         Причина в `READ_ONLY` — утверждение о мире, а не отписка. Названная команда обязана\n\
         существовать, разбираться и иметь вход из окна (клавишу или пункт меню).",
        broken.join("\n  ")
    );

    assert!(
        unexplained.is_empty(),
        "двери есть, а `Command` у них нет и места в `READ_ONLY` тоже: {unexplained:?}\n\
         Так появлялись «экраны без команды» (заходы 134–137): дверь есть, окно про неё не знает.\n\
         Два выхода: завести команду с клавишей и пунктом меню — или назвать дверь в `READ_ONLY`\n\
         с причиной, **почему окну она не нужна** (чтение состояния, вторая форма уже существующего\n\
         действия, событие ввода)."
    );
}
