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
