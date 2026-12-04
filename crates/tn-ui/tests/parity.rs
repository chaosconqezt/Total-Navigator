//! **Прямое направление I16: действие окна воспроизводится в `tn-tui`.**
//!
//! I16: «Поведение — в `tn-shell`; `tn-ui` и `tn-tui` — рендеры одного состояния. Фича сначала
//! наблюдаема через протокол, потом рисуется. **Действие, которое работает в окне и не
//! воспроизводится в `tn-tui`, — дефект.**»
//!
//! Обратное направление (дверь протокола без входа из окна) держит `crates/tn-tui/tests/reach.rs`.
//! Прямое не держал никто: окно рисуется, фича «есть», а протокол про неё молчит — и проверить
//! нечем, потому что окно в песочнице не собирается.
//!
//! ## Почему проверка по тексту, а не прогоном окна
//!
//! Окно требует дисплея и GPUI. Но дыра не в пикселях: она в **вызове модели**. Окно говорит с
//! состоянием единственной дверью — `self.shell.<метод>(…)`. Если метод меняет состояние
//! (`&mut self`), а пути из протокола к нему нет, это дыра, как её ни нарисуй.
//!
//! ## Что считается путём
//!
//! Метод достижим, если до него можно дойти от двери протокола по вызовам `self.<метод>(` —
//! транзитивно. Дверь протокола — любой `shell.<метод>(` в `crates/tn-tui/src`, а также метод,
//! который зовёт `dispatch` для `Command` с клавишей (окно зовёт метод напрямую, `TUI` нажимает
//! клавишу — путь один).
//!
//! ## Почему `WINDOW_ONLY` не свалка
//!
//! Каждая запись — утверждение: «протоколу этот вызов не нужен, потому что…». Три проверки
//! держат список честным: запись без вызова окна — ложь; запись о `&self`-чтении — недоразумение
//! (чтениям дверь не нужна по природе); запись о методе, до которого протокол всё-таки доходит, —
//! лишняя работа вместо честного маршрута.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("корень репозитория находится")
}

fn read(relative: &str) -> String {
    fs::read_to_string(root().join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
}

fn rust_files(base: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root().join(base)];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            for child in fs::read_dir(&path).unwrap() {
                stack.push(child.unwrap().path());
            }
            continue;
        }
        if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Тело `fn <name>` из текста: от имени до парной закрывающей скобки.
fn bodies(text: &str, name: &str) -> Vec<String> {
    let needle = format!("fn {name}(");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(&needle) {
        let start = from + at;
        let Some(open) = text[start..].find('{') else {
            break;
        };
        let mut depth = 0i32;
        let mut end = start + open;
        for (offset, ch) in text[start + open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + open + offset + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(text[start..end].to_string());
        from = end.max(start + needle.len());
    }
    out
}

/// **Чего протоколу не нужно, и почему.** Пустой список — не цель: цель в том, чтобы каждая
/// запись называла причину. Появился новый вызов — тест краснеет и просит слов.
const WINDOW_ONLY: &[(&str, &str)] = &[
    (
        "tick_budgeted",
        "кадр окна: очередь разбирается порцией по бюджету времени. У протокола кадров нет — `wait` \
         разбирает до конца, и это сильнее, а не слабее",
    ),
    (
        "take_quit",
        "хозяин цикла: окно забирает флаг выхода в своём кадре, `tn-tui` завершает цикл дверью `quit` \
         и повторной обработки не требует",
    ),
    (
        "press_main",
        "общий слой клавиши: окно зовёт `press_main`, `tn-tui` — `press`; разница только в том, \
         проваливается ли нажатие в `F3`/`F4` (`press_main` нарочно не проваливается), и это \
         осознанное правило, а не развилка поведения",
    ),
];

/// Мутирующие методы, до которых у протокола есть **другой** маршрут: окно зовёт их мышью
/// напрямую, а `TUI` добивается того же состояния клавишами через общий слой.
///
/// Это не «исключение из правила», а его исполнение: путь есть, просто он не по имени метода.
/// Каждая запись называет **чем** достигается то же состояние — иначе это отписка.
const SAME_STATE_VIA_KEY: &[(&str, &str)] = &[
    ("dialog_focus_row", "`key up`/`key down` → `dialog_row_step`/`dialog_pick_step`"),
    ("dialog_pick_to", "`key up`/`key down` → `dialog_pick_step`"),
    ("dialog_toggle_row_at", "`key space`/`key enter` в карточке свойств"),
    ("dialog_input_changed", "`type <текст>` — набор в активное поле"),
    ("dialog_field_changed", "`type <текст>` и `field <номер>`"),
    ("dialog_date_changed", "`date <строка> <значение>`"),
    ("menu_select", "`key down`/`key up`/`key enter` в открытом меню"),
    ("window_menu_select", "`key @editor|@viewer down`/`enter`"),
    ("clear_filter", "дверь `unfilter`"),
];

#[test]
fn every_mutating_shell_call_in_the_window_has_a_way_from_the_protocol() {
    // --- что зовёт окно ---
    let mut window_calls: BTreeSet<String> = BTreeSet::new();
    for path in rust_files("crates/tn-ui/src") {
        let text = fs::read_to_string(&path).unwrap_or_default();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let mut rest = trimmed;
            while let Some(at) = rest.find(".shell.") {
                let after = &rest[at + ".shell.".len()..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() && after[name.len()..].starts_with('(') {
                    window_calls.insert(name);
                }
                rest = after;
            }
        }
    }
    assert!(
        window_calls.len() > 80,
        "разбор вызовов окна сломался: нашлось {}",
        window_calls.len()
    );

    // --- тела методов `tn-shell`: для сигнатур и для графа вызовов ---
    let mut shell_bodies: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut mutating: BTreeSet<String> = BTreeSet::new();
    let mut shell_text = String::new();
    for path in rust_files("crates/tn-shell/src") {
        shell_text.push_str(&fs::read_to_string(&path).unwrap_or_default());
    }
    // Первый проход — собрать тела всех методов, которые вообще есть.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for call in &window_calls {
        let found = bodies(&shell_text, call);
        assert!(
            !found.is_empty(),
            "окно зовёт `self.shell.{call}(…)`, а такого метода в `tn-shell` нет"
        );
        for body in &found {
            if body[..body.find('{').unwrap_or(body.len())].contains("&mut self") {
                mutating.insert(call.clone());
            }
        }
        shell_bodies.insert(call.clone(), found);
        seen.insert(call.clone());
    }

    // --- граф: дверь протокола → метод → self.<метод> ---
    let mut reach: BTreeSet<String> = BTreeSet::new();
    for path in rust_files("crates/tn-tui/src") {
        let text = fs::read_to_string(&path).unwrap_or_default();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let mut rest = trimmed;
            while let Some(at) = rest.find("shell.") {
                let after = &rest[at + "shell.".len()..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() && after[name.len()..].starts_with('(') {
                    reach.insert(name);
                }
                rest = after;
            }
        }
    }
    // `Command` с клавишей: окно зовёт метод напрямую, `TUI` нажимает клавишу.
    let keys = read("crates/tn-core/src/keys.rs");
    let bound: BTreeSet<&str> = {
        let mut set = BTreeSet::new();
        for line in keys.lines() {
            if !line.contains("bind(") {
                continue;
            }
            if let Some(at) = line.find("Command::") {
                let tail = &line[at + "Command::".len()..];
                let name: String = tail
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    set.insert(name.as_str());
                }
            }
        }
        set
    };
    for body in bodies(&shell_text, "dispatch") {
        for (command, method) in dispatch_routes(&body) {
            if bound.contains(command.as_str()) {
                reach.insert(method);
            }
        }
    }

    // Замыкание по `self.<метод>(`.
    loop {
        let before = reach.len();
        for name in reach.clone() {
            for body in bodies(&shell_text, &name) {
                for called in called_methods(&body) {
                    reach.insert(called);
                }
            }
        }
        if reach.len() == before {
            break;
        }
    }

    let innocent: BTreeSet<&str> = WINDOW_ONLY.iter().map(|(n, _)| *n).collect();
    let via_key: BTreeSet<&str> = SAME_STATE_VIA_KEY.iter().map(|(n, _)| *n).collect();

    let mut holes: Vec<&String> = mutating
        .iter()
        .filter(|name| {
            !reach.contains(*name)
                && !innocent.contains(name.as_str())
                && !via_key.contains(name.as_str())
        })
        .collect();
    holes.sort();
    assert!(
        holes.is_empty(),
        "окно меняет состояние методами, до которых протокол не доходит: {holes:?}\n\
         Это и есть дыра I16: фича нарисована, а `state` про неё молчит.\n\
         Три выхода: дверь протокола; запись в `SAME_STATE_VIA_KEY` (если то же состояние\n\
         достигается клавишей — назовите какой); запись в `WINDOW_ONLY` (если протоколу\n\
         вызов не нужен по природе — назовите почему)."
    );

    // Список «не нужно» не должен гнить: запись о том, чего окно не зовёт, — ложь.
    let ghosts: Vec<&str> = WINDOW_ONLY
        .iter()
        .chain(SAME_STATE_VIA_KEY.iter())
        .map(|(name, _)| *name)
        .filter(|name| !seen.contains(*name))
        .collect();
    assert!(
        ghosts.is_empty(),
        "записи о методах, которых окно не зовёт: {ghosts:?} — уберите или назовите заново"
    );

    // `&self`-чтению дверь не нужна: держать его в `WINDOW_ONLY` — недоразумение.
    let pointless: Vec<&str> = WINDOW_ONLY
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !mutating.contains(*name))
        .collect();
    assert!(
        pointless.is_empty(),
        "эти методы не меняют состояние — `WINDOW_ONLY` им не нужен: {pointless:?}"
    );

    // Запись «то же через клавишу» при наличии прямого пути — лишняя: маршрут уже есть.
    let redundant: Vec<&str> = SAME_STATE_VIA_KEY
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| reach.contains(*name))
        .collect();
    assert!(
        redundant.is_empty(),
        "у этих методов ЕСТЬ прямой путь из протокола, запись лишняя: {redundant:?}"
    );
}

/// `Command::X => self.m(`, `Command::X => { … self.m( … }` — маршруты диспетчера.
fn dispatch_routes(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = body.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(at) = line.find("Command::") else {
            continue;
        };
        let tail = &line[at + "Command::".len()..];
        let command: String = tail
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if command.is_empty() || !tail.contains("=>") {
            continue;
        }
        if let Some(name) = first_self_call(&tail[tail.find("=>").unwrap() + 2..]) {
            out.push((command, name));
            continue;
        }
        // Блочная ветка: ищем первый `self.<метод>(` в следующих строках.
        for next in lines.by_ref().take(6) {
            if let Some(name) = first_self_call(next) {
                out.push((command, name));
                break;
            }
            if next.trim_start().starts_with("Command::") {
                break;
            }
        }
    }
    out
}

fn first_self_call(text: &str) -> Option<String> {
    let at = text.find("self.")?;
    let tail = &text[at + "self.".len()..];
    let name: String = tail
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty() && tail[name.len()..].starts_with('(')).then_some(name)
}

fn called_methods(body: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = body;
    while let Some(at) = rest.find("self.") {
        let tail = &rest[at + "self.".len()..];
        let name: String = tail
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && tail[name.len()..].starts_with('(') {
            out.insert(name);
        }
        rest = tail;
    }
    out
}
