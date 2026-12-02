//! Гигиена документации: карта, якоря, очередь карточек, длина.
//!
//! Повод — разбор `docs/` (заход 13). `INDEX.md` держал номера строк: `KEYS.md §9` указывал
//! на 387–398, а §9 к этому времени уехал на 425; `FS-SAFETY.md §4/§5/§7` сдвинулись на целый
//! раздел и вели в чужой текст. Пять строк таблицы из пятнадцати уводили мимо — и заметить это
//! можно было только вручную. Правило проверяется по файлам, поэтому работает в общем `cargo test`
//! и не требует ни GPU, ни человека.
//!
//! Что охраняется:
//! 1. каждый `docs/*.md` назван в `INDEX.md` (иначе документ есть, а входа в него нет);
//! 2. каждый файл, названный в `INDEX.md` и в комментариях кода, существует;
//! 3. каждый `§<номер>` из таблицы «Куда идти с вопросом» существует заголовком `## <номер>.`;
//! 4. в `INDEX.md` нет номеров строк: `§9 (387–398)` и `gui.rs:1088` — запрещены;
//! 5. `docs/tasks/` — очередь, а не архив: только `decided.md` и `_TEMPLATE.md`;
//! 6. процессные документы ≤ 150 строк, каждый документ отнесён к одной из двух групп.
//!
//! Тест имеет право на `unwrap`/`expect`: он так и говорит «нет».

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Процессные документы: читаются целиком, потому и короткие.
const PROCESS_DOCS: &[&str] = &[
    "AGENTS.md",
    "docs/INDEX.md",
    "docs/PLAN.md",
    "docs/SKILLS.md",
    "docs/UNDO.md",
    "docs/PORT.md",
    "docs/PORT-BACKLOG.md",
    "docs/REFERENCES.md",
    "docs/tasks/decided.md",
    "docs/tasks/_TEMPLATE.md",
];

/// Справочники и приёмка: лимита нет, читаются разделом по якорю.
const REFERENCE_DOCS: &[&str] = &[
    "docs/ARCHITECTURE.md",
    "docs/FS-SAFETY.md",
    "docs/GAPS.md",
    "docs/GUI.md",
    "docs/HEADLESS.md",
    "docs/INVARIANTS.md",
    "docs/KEYS.md",
    "docs/SMOKE.md",
    "docs/UI.md",
];

/// Предел процессного документа.
const PROCESS_LIMIT: usize = 150;

/// Корень репозитория: тест живёт в `crates/tn-tui/tests`.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("корень репозитория находится")
}

fn read(relative: &str) -> String {
    let path = root().join(relative);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} читается: {error}", path.display()))
}

fn lines(relative: &str) -> usize {
    read(relative).lines().count()
}

/// Имена всех документов `docs/*.md` — без `docs/`.
fn doc_names() -> Vec<String> {
    let mut names = Vec::new();
    let dir = root().join("docs");
    let entries = fs::read_dir(&dir).expect("docs/ читается");
    for entry in entries {
        let path = entry.expect("элемент каталога читается").path();
        let is_md = path.extension().is_some_and(|ext| ext == "md");
        if is_md {
            let name = path
                .file_name()
                .expect("у файла есть имя")
                .to_string_lossy()
                .into_owned();
            names.push(name);
        }
    }
    names.sort();
    names
}

/// Строки первой таблицы `INDEX.md` («Куда идти с вопросом») — до заголовка `## `.
fn index_rows() -> Vec<(String, String)> {
    let source = read("docs/INDEX.md");
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in source.lines() {
        if line.starts_with("| Вопрос |") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if !line.starts_with('|') {
            break;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').collect();
        if cells.len() < 3 || cells[0].trim().starts_with("---") {
            continue;
        }
        rows.push((cells[1].trim().to_string(), cells[2].trim().to_string()));
    }
    assert!(rows.len() > 10, "таблица «Куда идти с вопросом» не разобралась");
    rows
}

/// Обратные кавычки из ячейки: `` `KEYS.md` `` → `KEYS.md`.
fn strip_ticks(cell: &str) -> String {
    cell.replace('`', "")
}

/// Номера разделов (`§7`, `§7b`, `§1а`, `§I17`) из ячейки «Раздел».
fn section_tokens(cell: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut rest = cell;
    while let Some(at) = rest.find('§') {
        let tail = &rest[at + '§'.len_utf8()..];
        let token: String = tail.chars().take_while(|c| c.is_alphanumeric()).collect();
        if !token.is_empty() {
            rest = &tail[token.len()..];
            tokens.push(token);
        } else {
            rest = tail;
        }
    }
    tokens
}

/// Есть ли в документе заголовок `## <номер>.` (или `## <номер>` без точки).
fn has_section(source: &str, token: &str) -> bool {
    source.lines().any(|line| {
        let Some(heading) = line.strip_prefix("## ") else {
            return false;
        };
        let Some(rest) = heading.strip_prefix(token) else {
            return false;
        };
        rest.is_empty() || rest.starts_with('.') || rest.starts_with(' ')
    })
}

/// Пути вида «каталог `docs`, файл `.md`», упомянутые в тексте.
fn mentioned_docs(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for (index, _) in text.match_indices("docs/") {
        let tail = &text[index + "docs/".len()..];
        let name: String = tail
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == '/' || *c == '.')
            .collect();
        let name = name.trim_end_matches(['.', '/']).to_string();
        // `docs/tasks/<задача>.md` — образец, а не файл: такие имена не проверяем.
        // Проверяем только ссылки на документы: каталоги, образцы (`<задача>`) и
        // тестовые имена файлов (`docs/notes.txt` из фикстуры) — не документы.
        if !name.ends_with(".md") || name.contains('<') {
            continue;
        }
        found.insert(format!("docs/{name}"));
    }
    found
}

#[test]
fn every_document_is_named_in_the_index() {
    // Документ, которого нет в карте, — мёртвый груз: агент про него не узнает.
    let index = read("docs/INDEX.md");
    let mut missing = Vec::new();
    for name in doc_names() {
        // Сама карта — вход, а не строка в себе.
        if name == "INDEX.md" {
            continue;
        }
        if !index.contains(&name) {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "в INDEX.md нет строки про: {}\n\
         Каждый документ должен быть в таблице «Куда идти с вопросом» или «Не читать».",
        missing.join(", ")
    );
}

#[test]
fn every_file_the_index_names_exists() {
    let index = read("docs/INDEX.md");
    let mut missing = Vec::new();
    for path in mentioned_docs(&index) {
        if !root().join(&path).is_file() {
            missing.push(path);
        }
    }
    assert!(
        missing.is_empty(),
        "INDEX.md ссылается на несуществующее: {}",
        missing.join(", ")
    );
}

#[test]
fn every_section_number_the_index_names_exists() {
    // Это и есть замена номерам строк: `§9` обязан найтись заголовком, а не «где-то там».
    let mut broken = Vec::new();
    for (file_cell, section_cell) in index_rows() {
        let file = strip_ticks(&file_cell);
        let path = if file.starts_with("docs/") {
            file.clone()
        } else {
            format!("docs/{file}")
        };
        if !root().join(&path).is_file() {
            broken.push(format!("{file}: файла нет"));
            continue;
        }
        let source = read(&path);
        for token in section_tokens(&section_cell) {
            if !has_section(&source, &token) {
                broken.push(format!("{file}: §{token} — заголовка `## {token}.` нет"));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "карта ведёт мимо раздела:\n{}\n\
         Раздел задаётся номером заголовка; перенумеровали — поправьте карту.",
        broken.join("\n")
    );
}

#[test]
fn the_index_has_no_line_numbers() {
    // Оба вида адресов уже подводили: `KEYS.md §9 387–398` увёл в §7c-бис,
    // `gui.rs:1088` перестал быть `apply_windows`.
    let source = read("docs/INDEX.md");
    let mut broken = Vec::new();
    for (number, line) in source.lines().enumerate() {
        if line.contains(".rs:") {
            broken.push(format!("строка {}: адрес файла кода с номером строки: {line}", number + 1));
        }
        // Диапазон строк жил отдельной ячейкой (`| 387–398 |`); `§2–3` — номер раздела, он законен.
        for cell in line.trim_matches('|').split('|') {
            if cell_is_line_range(cell.trim()) {
                broken.push(format!("строка {}: диапазон строк в ячейке «{}»", number + 1, cell.trim()));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "в карте появились номера строк:\n{}",
        broken.join("\n")
    );
}

/// Ячейка целиком из диапазонов строк: `387–398`, `217–350, 355–360`.
fn cell_is_line_range(cell: &str) -> bool {
    let mut parts = cell.split(',');
    let mut seen = false;
    for part in &mut parts {
        let part = part.trim();
        let (low, high) = match part.split_once('–') {
            Some((low, high)) => (low, high),
            None => return false,
        };
        let numeric = |value: &str| !value.is_empty() && value.chars().all(|c| c.is_ascii_digit());
        if !numeric(low) || !numeric(high) {
            return false;
        }
        seen = true;
    }
    seen
}

#[test]
fn tasks_holds_the_queue_not_an_archive() {
    // Правило «закрытая карточка удаляется» держится на памяти; теперь — на тесте.
    let dir = root().join("docs/tasks");
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir).expect("docs/tasks читается") {
        let path = entry.expect("элемент каталога читается").path();
        names.push(
            path.file_name()
                .expect("у файла есть имя")
                .to_string_lossy()
                .into_owned(),
        );
    }
    names.sort();
    let allowed = ["_TEMPLATE.md", "decided.md"];
    let unexpected: Vec<&String> = names.iter().filter(|n| !allowed.contains(&n.as_str())).collect();
    assert!(
        unexpected.is_empty(),
        "в docs/tasks лежит не карточка очереди: {}\n\
         Закрытая карточка удаляется, её итог — строка «Заход N» в PLAN.md.",
        unexpected
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

#[test]
fn documents_are_classified_and_the_short_ones_stay_short() {
    // Мёртвое правило («≤150 для всех»), которое нарушали 8 файлов из 15, заменено на два списка.
    // Тест падает и на новом документе без классификации: иначе он тихо вырастет до 400 строк.
    let mut unclassified = Vec::new();
    for name in doc_names() {
        let path = format!("docs/{name}");
        if !PROCESS_DOCS.contains(&path.as_str()) && !REFERENCE_DOCS.contains(&path.as_str()) {
            unclassified.push(path);
        }
    }
    assert!(
        unclassified.is_empty(),
        "документ не отнесён ни к процессным, ни к справочникам: {}\n\
         Добавьте путь в PROCESS_DOCS или REFERENCE_DOCS в этом тесте.",
        unclassified.join(", ")
    );

    let mut too_long = Vec::new();
    for path in PROCESS_DOCS {
        let count = lines(path);
        if count > PROCESS_LIMIT {
            too_long.push(format!("{path}: {count} строк"));
        }
    }
    assert!(
        too_long.is_empty(),
        "процессный документ длиннее {PROCESS_LIMIT} строк: {}",
        too_long.join(", ")
    );
}

#[test]
fn documents_named_in_code_exist() {
    // Код ссылается на документы по имени (`docs/HEADLESS.md` §3). Переименование без правки
    // комментария оставляло бы ссылку в никуда — теперь это красный тест.
    let mut missing = BTreeSet::new();
    for crate_dir in fs::read_dir(root().join("crates")).expect("crates читается") {
        let dir = crate_dir.expect("элемент каталога читается").path();
        if !dir.is_dir() {
            continue;
        }
        for sub in ["src", "tests"] {
            collect_mentions(&dir.join(sub), &mut missing);
        }
    }
    assert!(
        missing.is_empty(),
        "код ссылается на несуществующие документы: {}",
        missing.iter().cloned().collect::<Vec<_>>().join(", ")
    );
}

fn collect_mentions(dir: &Path, missing: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("элемент каталога читается").path();
        if path.is_dir() {
            collect_mentions(&path, missing);
            continue;
        }
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        for doc in mentioned_docs(&source) {
            if !root().join(&doc).is_file() {
                missing.insert(doc);
            }
        }
    }
}

/// Весь исходник каталога в одну строку: правила ниже ищут литералы по тексту.
fn collect_sources(dir: &Path, into: &mut String) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_sources(&path, into);
            continue;
        }
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        if let Ok(source) = fs::read_to_string(&path) {
            into.push_str(&source);
            into.push('\n');
        }
    }
}

/// Строки протокола, которые в таблицах выглядят командой, но ею не являются:
/// это нажатия (`space` через `key space`) и имена диалогов. Список короткий и
/// именованный намеренно: новое имя здесь — повод перечитать правило.
/// Сравнение идёт по первому слову, поэтому `Num +` попадает сюда как `Num`.
const KEY_ROWS: &[&str] = &["space", "F2", "F5", "F7", "F8", "Shift+F4", "Num"];

#[test]
fn every_protocol_command_in_the_docs_exists_in_the_protocol() {
    // Повод — 007: сетку убрали, а `docs/HEADLESS.md` продолжал обещать `grid <n>`
    // и `grid`. Агент послал бы команду и получил отказ. Правило читает документ
    // и ищет строковый литерал команды в разборе `tn-tui`.
    let doc = read("docs/HEADLESS.md");
    // Разбор протокола живёт не в одном `main.rs`, а в `src/protocol/*` (заход 34):
    // правило читает каталог целиком, иначе оно краснеет на живой команде.
    let mut source = String::new();
    collect_sources(&root().join("crates/tn-tui/src"), &mut source);
    let mut missing = Vec::new();
    for line in doc.lines() {
        let Some(cell) = line.strip_prefix("| `") else {
            continue;
        };
        let Some(end) = cell.find('`') else {
            continue;
        };
        let first = cell[..end].split_whitespace().next().unwrap_or("");
        if first.is_empty() || KEY_ROWS.contains(&first) {
            continue;
        }
        if !source.contains(&format!("\"{first}\"")) {
            missing.push(first.to_string());
        }
    }
    assert!(
        missing.is_empty(),
        "протокол документирует команды, которых нет в `tn-tui`: {}\n\
         Команда удалена из кода — удалите строку из HEADLESS.md (или наоборот).",
        missing.join(", ")
    );
}
