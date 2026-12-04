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
    "docs/START.md",
    "docs/INDEX.md",
    "docs/PLAN.md",
    "docs/JOURNAL.md",
    "docs/SKILLS.md",
    "docs/UNDO.md",
    "docs/PORT.md",
    "docs/PLAN-archive.md",
    "docs/REFERENCES.md",
    "docs/SANDBOX.md",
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

/// Строка захода в `JOURNAL.md` — итог, а не пересказ захода. Предел появился после того, как
/// отдельные строки выросли до 5 000 символов: агент читал таблицу и захлёбывался ещё до кода.
/// История заходов 5–40 уехала в `PLAN-archive.md` и там предела не имеет — её читают вопросом.
#[test]
fn the_journal_rows_stay_readable() {
    const ROW_LIMIT: usize = 1200;
    let mut too_long = Vec::new();
    for line in read("docs/JOURNAL.md").lines() {
        if !line.starts_with("| **Заход") {
            continue;
        }
        let chars = line.chars().count();
        if chars > ROW_LIMIT {
            let name: String = line.chars().take(28).collect();
            too_long.push(format!("{name}… — {chars} символов"));
        }
    }
    assert!(
        too_long.is_empty(),
        "строка захода длиннее {ROW_LIMIT} символов: {}\n\
         Итог — что сделано, чем проверено, статус. Разбор по темам — `docs/GAPS.md`, история — \
         `PLAN-archive.md`.",
        too_long.join("; ")
    );
}

/// Карточка в `tasks/` — вход в работу, а не отчёт: её читают до первой правки. Предел тот же,
/// что у процессных документов, — 150 строк; всё, что длиннее, разбирается по темам в `docs/`.
#[test]
fn cards_in_tasks_fit_one_screen() {
    const CARD_LIMIT: usize = 150;
    let dir = root().join("tasks");
    let mut too_long = Vec::new();
    for entry in fs::read_dir(&dir).expect("tasks/ читается") {
        let path = entry.expect("элемент каталога читается").path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("карточка читается");
        let lines = text.lines().count();
        if lines > CARD_LIMIT {
            too_long.push(format!("{}: {lines} строк", path.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    assert!(
        too_long.is_empty(),
        "карточка длиннее {CARD_LIMIT} строк: {}\n\
         Разбор — в `docs/GAPS.md` (с разделом на тему), в карточке остаётся очередь и адреса.",
        too_long.join(", ")
    );
}

// ------------------------------------------------------------------ очередь задач
//
// Четыре сторожа реестра: ID, тема, зависимости, архив. Они держат правила без интерфейса, поэтому
// ни `scripts/cards.py`, ни правка руками не могут тихо развалить дерево.

/// Значение поля `**Поле:**` из строки метаданных карточки. Пусто, если поля нет.
fn card_field(text: &str, name: &str) -> Option<String> {
    for line in text.lines().take(6) {
        if let Some(rest) = line.split(&format!("**{name}:**")).nth(1) {
            let value = rest.split("  ").next().unwrap_or(rest).trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// ID карточки — первое слово после `# Карточка `, до `:` (у слитых карточек второй ID в заголовке).
fn card_id(text: &str) -> Option<String> {
    let title = text.lines().next()?;
    let rest = title.strip_prefix("# Карточка ")?;
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    (!id.is_empty()).then_some(id)
}

/// Все открытые карточки: ID → (файл, текст).
fn open_cards() -> std::collections::BTreeMap<String, (String, String)> {
    let mut cards = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root().join("tasks")).expect("tasks/ читается") {
        let path = entry.expect("элемент каталога читается").path();
        if path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name == "ТЕМЫ.md" {
            continue;
        }
        let text = fs::read_to_string(&path).expect("карточка читается");
        let id = card_id(&text).unwrap_or_else(|| panic!("у карточки {name} нет ID в заголовке"));
        assert!(
            cards.insert(id.clone(), (name.clone(), text)).is_none(),
            "ID {id} встречается дважды (второй файл — {name})"
        );
    }
    cards
}

#[test]
fn every_card_has_a_unigue_id_and_a_known_theme() {
    let themes: Vec<String> = fs::read_to_string(root().join("tasks/ТЕМЫ.md"))
        .expect("ТЕМЫ.md читается")
        .lines()
        .filter_map(|line| line.strip_prefix("| `").map(|rest| rest.split('`').next().unwrap_or("").to_string()))
        .collect();
    let mut problems = Vec::new();
    for (id, (name, text)) in open_cards() {
        match card_field(&text, "Тема") {
            None => problems.push(format!("{id} ({name}): нет строки метаданных `**Тема:**`")),
            Some(theme) if !themes.contains(&theme) => {
                problems.push(format!("{id} ({name}): тема «{theme}» не из `tasks/ТЕМЫ.md`"))
            }
            Some(_) => {}
        }
        if card_field(&text, "Приоритет").is_none() {
            problems.push(format!("{id} ({name}): нет `**Приоритет:**`"));
        }
    }
    assert!(
        problems.is_empty(),
        "реестр не сходится:\n{}\nПравила — `tasks/ТЕМЫ.md`, форма — `docs/tasks/_TEMPLATE.md`.",
        problems.join("\n")
    );
}

#[test]
fn dependencies_point_at_real_cards_and_do_not_loop() {
    let cards = open_cards();
    let mut edges: Vec<(String, String)> = Vec::new();
    for (id, (name, text)) in &cards {
        let Some(list) = card_field(text, "Ждёт") else {
            panic!("{id} ({name}): нет поля `**Ждёт:**` (пусто — пишется как `—`)");
        };
        for dep in list.split(',').map(str::trim).filter(|d| *d != "—" && !d.is_empty()) {
            assert!(
                cards.contains_key(dep),
                "{id} ({name}) ждёт {dep}, а такой карточки в `tasks/` нет\n\
                 Закрытая зависимость — это уже не блокировка: уберите её из `**Ждёт:**`."
            );
            edges.push((dep.to_string(), id.clone()));
        }
    }
    // Цикл ищется обходом в глубину: если вернулись в начатую вершину — цикл.
    fn walk(
        id: &str,
        edges: &[(String, String)],
        state: &mut std::collections::BTreeMap<String, u8>,
    ) {
        match state.get(id).copied().unwrap_or(0) {
            1 => panic!("в зависимостях карточек цикл, и он проходит через {id}"),
            2 => return,
            _ => {}
        }
        state.insert(id.to_string(), 1);
        for (from, to) in edges {
            if to == id {
                walk(from, edges, state);
            }
        }
        state.insert(id.to_string(), 2);
    }
    let mut state = std::collections::BTreeMap::new();
    for (id, _) in &cards {
        walk(id, &edges, &mut state);
    }
}

#[test]
fn a_card_file_is_named_after_its_id() {
    // `ls tasks` должен читаться как список ID: имя = `<id в нижнем регистре>-<slug>.md`,
    // номер — три цифры. Иначе связь «ID ↔ файл» живёт только в голове.
    let mut wrong = Vec::new();
    for (id, (name, _)) in open_cards() {
        let expected_prefix = match id.split_once('-') {
            Some((kind, rest)) => {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                let tail: String = rest.chars().skip(digits.len()).collect();
                format!("{}-{}{}-", kind.to_lowercase(), format!("{digits:0>3}"), tail)
            }
            None => {
                wrong.push(format!("{id}: ID без «-»"));
                continue;
            }
        };
        if !name.starts_with(&expected_prefix) || !name.ends_with(".md") {
            wrong.push(format!("{name}: ожидалось имя на «{expected_prefix}…md»"));
        }
    }
    assert!(
        wrong.is_empty(),
        "файлы карточек названы не по ID:\n{}\n\
         Имя = `<id>-<slug>.md`, номер тремя цифрами: `fm-053-tot-li-element.md`.",
        wrong.join("\n")
    );
}

#[test]
fn the_roadmap_backlog_names_every_open_card() {
    // Бэклог в `roadmap/` — вид из карточек. Забыли пересобрать — тест скажет.
    let text = fs::read_to_string(root().join("roadmap/FM_roadmap.md")).expect("roadmap читается");
    let begin = text.find("<!-- backlog:begin").expect("в roadmap есть метка backlog:begin");
    let end = text.find("<!-- backlog:end").expect("в roadmap есть метка backlog:end");
    let block = &text[begin..end];
    let mut missing = Vec::new();
    for (id, (name, _)) in open_cards() {
        if !block.contains(&format!("**{id}**")) {
            missing.push(format!("{id} ({name})"));
        }
    }
    assert!(
        missing.is_empty(),
        "в бэклоге roadmap нет карточек: {}\n\
         Пересоберите вид: `python3 scripts/cards.py --roadmap`.",
        missing.join(", ")
    );
}

#[test]
fn the_window_view_names_every_card_that_needs_a_live_window() {
    // `**Проверка:**` — где закрывается карточка: `тест` (по умолчанию) или `окно` — только человеком
    // на живой машине. Список `roadmap/GUI_roadmap.md` — вид из этих карточек; забыли пересобрать —
    // тест скажет. Опечатка в значении (`окна`, `GUI`) — тоже отказ: иначе карточка молча выпадает
    // из очереди «посмотреть руками».
    let allowed = ["—", "тест", "окно"];
    let mut problems = Vec::new();
    let mut window_cards = Vec::new();
    for (id, (name, text)) in open_cards() {
        match card_field(&text, "Проверка") {
            None => {}
            Some(value) if !allowed.contains(&value.as_str()) => problems.push(format!(
                "{id} ({name}): `**Проверка:** {value}` — допустимо `—`, `тест` или `окно`"
            )),
            Some(value) if value == "окно" => window_cards.push(id),
            Some(_) => {}
        }
    }
    let text = fs::read_to_string(root().join("roadmap/GUI_roadmap.md")).expect("GUI-вид читается");
    let begin = text.find("<!-- gui:begin").expect("в GUI-виде есть метка gui:begin");
    let end = text.find("<!-- gui:end").expect("в GUI-виде есть метка gui:end");
    let block = &text[begin..end];
    for id in &window_cards {
        if !block.contains(&format!("**{id}**")) {
            problems.push(format!("{id}: проверяется в окне, но в `roadmap/GUI_roadmap.md` его нет"));
        }
    }
    assert!(
        problems.is_empty(),
        "вид «что проверяется в окне» не сходится:\n{}\n\
         Пересоберите вид: `python3 scripts/cards.py --roadmap`.",
        problems.join("\n")
    );
}

#[test]
fn a_closed_card_leaves_the_queue() {
    let mut closed = Vec::new();
    for (id, (name, text)) in open_cards() {
        if text.contains("**Статус:** [x]") {
            closed.push(format!("{id} ({name})"));
        }
    }
    assert!(
        closed.is_empty(),
        "в `tasks/` лежат закрытые карточки: {}\n\
         Закрытая уезжает в `archive/` (его агент не читает), итог — строка «Заход N» в `docs/JOURNAL.md`.",
        closed.join(", ")
    );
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
         Закрытая карточка удаляется, её итог — строка «Заход N» в `docs/JOURNAL.md`.",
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
const KEY_ROWS: &[&str] = &["space", "ctrl-l", "F2", "F5", "F7", "F8", "Shift+F4", "Num"];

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

/// Документы, где пути `crates/…` проверяются: справочники, процессные документы, роадмап и очередь.
/// Исключения названы, а не подразумеваются: `PLAN-archive.md` говорит об удалённых карточках и
/// заходах намеренно (это история), `REFERENCES.md` — про чужие проекты, а их путей у нас нет.
fn docs_to_check() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut add_dir = |dir: &str, ext: &str| {
        let Ok(entries) = fs::read_dir(root().join(dir)) else {
            return;
        };
        let mut found: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|found| found == ext))
            .collect();
        found.sort();
        paths.extend(found);
    };
    add_dir("docs", "md");
    add_dir("roadmap", "md");
    add_dir("tasks", "md");
    paths.push(root().join("AGENTS.md"));
    paths.retain(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name != "PLAN-archive.md" && name != "REFERENCES.md"
    });
    paths
}

/// Пути модулей из строки: `crates/tn-…`, а также голый `tn-…/src/….rs` — документы пишут
/// «в `tn-fs/src/textfile.rs`» не реже, чем полный путь, и голый путь был невидим проверке
/// (заход 127: 236 таких адресов в документах, сторож видел только те, что с `crates/`).
/// `{a,b}` раскрывается, хвостовая пунктуация снимается.
fn crate_paths(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("crates/") {
        let tail = &rest[at..];
        let token: String = tail
            .chars()
            .take_while(|c| {
                c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '{' | '}' | ',' | ' ')
            })
            .collect();
        let token = token.trim_end_matches(['.', '/', ',', ' ']).to_string();
        rest = &rest[at + token.len().max(1)..];
        if token.contains(' ') && !token.contains('{') {
            // Пробел — конец пути: `crates/tn-fs/src` — это каталог, а дальше слова текста.
            found.push(token.split_whitespace().next().unwrap_or("").to_string());
            continue;
        }
        match (token.find('{'), token.find('}')) {
            (Some(open), Some(close)) if close > open => {
                let prefix = &token[..open];
                let suffix = &token[close + 1..];
                for variant in token[open + 1..close].split(',') {
                    let variant = variant.trim();
                    if !variant.is_empty() {
                        found.push(format!("{prefix}{variant}{suffix}"));
                    }
                }
            }
            _ => found.push(token),
        }
    }
    // Голые пути `tn-…/src/….rs`: берём слова строки, отделяя пунктуацию.
    for word in line.split(|c: char| c.is_whitespace() || matches!(c, '`' | '(' | ')' | ',' | ';')) {
        let word = word.trim_matches(|c: char| matches!(c, '`' | '*' | '|' | '\'' | '"' | ':' | '.'));
        if word.starts_with("tn-") && word.contains("/src/") && word.ends_with(".rs") {
            found.push(word.to_string());
        }
    }
    found
}

#[test]
fn every_crate_path_in_the_docs_exists() {
    // Повод — заход 65: `ARCHITECTURE.md` полгода описывал `tn-view`/`tn-edit` отдельными
    // бинарниками, а `HEADLESS.md` держал каталог скриптов, которого нет. Имя устаревает молча,
    // поэтому адрес проверяется на диске. Имена чужих проектов (`crates/fm-*`, `crates/atlas-*`)
    // и первая версия — вне проверки: это не наши пути.
    let mut missing = Vec::new();
    for path in docs_to_check() {
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let name = path
            .strip_prefix(root())
            .unwrap_or(&path)
            .display()
            .to_string();
        // Живой документ говорит, что есть; журнал — что было; планы и карточки — что будет.
        // Поэтому голый путь (`tn-fs/src/textfile.rs`) сверяется только с живым документом:
        // `JOURNAL` хранит удалённые файлы (`tn-fs/src/text.rs`), а `roadmap`/`tasks` называют
        // ещё не созданные (`tn-core/src/syntax.rs`, F4-14). Полный путь `crates/…` — как раньше.
        let is_live = (name.starts_with("docs/") && !name.ends_with("JOURNAL.md"))
            || name == "AGENTS.md";
        for line in source.lines() {
            for candidate in crate_paths(line) {
                if candidate.starts_with("tn-") && !is_live {
                    continue;
                }
                // Голый `tn-…/src/….rs` живёт в `crates/`.
                let full = if candidate.starts_with("tn-") {
                    format!("crates/{candidate}")
                } else {
                    candidate.clone()
                };
                let owner = full
                    .strip_prefix("crates/")
                    .unwrap_or("")
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .to_string();
                // `crates/` без имени и чужие проекты (`fm-*` — первая версия, `atlas-*` — референс)
                // не проверяются: это не наши пути.
                if !owner.starts_with("tn-") {
                    continue;
                }
                if !root().join(&full).exists() {
                    missing.push(format!("{name}: {full}"));
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "документы называют несуществующие пути:\n{}\n\
         Файл переименован или удалён — поправьте адрес (или уберите его из документа).",
        missing.join("\n")
    );
}

/// Крейты из `Cargo.toml` — участники workspace, как их видит сборка.
fn workspace_crates() -> BTreeSet<String> {
    let manifest = read("Cargo.toml");
    let start = manifest.find("members = [").expect("в Cargo.toml есть members");
    let rest = &manifest[start..];
    let end = rest.find(']').expect("список members закрывается");
    let mut crates = BTreeSet::new();
    for piece in rest[..end].split("crates/") {
        let name: String = piece
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-')
            .collect();
        if name.starts_with("tn-") {
            crates.insert(name);
        }
    }
    crates
}

#[test]
fn the_crate_map_matches_the_workspace() {
    // Схема и таблица в `ARCHITECTURE.md` §1 — то, чем агент отвечает на «из чего состоит
    // проект». Крейт, которого нет в `Cargo.toml` (как `tn-view`/`tn-edit`), — не мелочь:
    // его ищут, о нём проектируют. Сверяются только схема и таблица — не проза раздела.
    let source = read("docs/ARCHITECTURE.md");
    let section = {
        let start = source.find("## 1. Крейты").expect("раздел «Крейты» есть");
        let rest = &source[start..];
        let end = rest.find("## 1а.").expect("за разделом идёт §1а");
        rest[..end].to_string()
    };
    let mut named = BTreeSet::new();
    let mut in_map = false;
    for line in section.lines() {
        if line.trim_start().starts_with("```") {
            in_map = !in_map;
            continue;
        }
        let tokens: Vec<String> = if in_map {
            // Схема: имена по всему блоку, `tn-platform ↗` и `tn-gui-tests (…)` тоже считаются.
            line.split(|c: char| !(c.is_alphanumeric() || c == '-'))
                .filter(|token| token.starts_with("tn-") && token.len() > 3)
                .map(str::to_string)
                .collect()
        } else if let Some(cell) = line.strip_prefix("| `") {
            // Таблица: первый столбец целиком, дальше текст про другие крейты.
            let end = cell.find('`').unwrap_or(0);
            vec![cell[..end].to_string()]
        } else {
            Vec::new()
        };
        for token in tokens {
            if !token.contains("tn-") {
                continue;
            }
            named.extend(
                token
                    .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                    .filter(|part| part.starts_with("tn-") && part.len() > 3)
                    .map(str::to_string),
            );
        }
    }
    let manifest = workspace_crates();
    let phantom: Vec<&str> = named.difference(&manifest).map(String::as_str).collect();
    let hidden: Vec<&str> = manifest.difference(&named).map(String::as_str).collect();
    assert!(
        phantom.is_empty(),
        "ARCHITECTURE.md §1 называет крейты, которых нет в Cargo.toml: {}\n\
         Крейт удалён или задуман — схема обязана говорить только о том, что есть.",
        phantom.join(", ")
    );
    assert!(
        hidden.is_empty(),
        "в Cargo.toml есть крейты, которых нет в схеме §1: {}\n\
         Новый крейт начинается со схемы и строки таблицы.",
        hidden.join(", ")
    );
}

#[test]
fn every_mechanism_address_in_the_map_exists() {
    // `ARCHITECTURE.md` §1а — вход в код для режима ревью: «механика → файл и структура».
    // Адрес пишется без `crates/` (`tn-core/src/pane.rs::Pane`), поэтому проверка своя: файл
    // на месте и названная структура в его крейте встречается. Иначе карта уводит в пустоту —
    // ровно так в §7 жил `viewer_panel`, слой из отвергнутого варианта.
    let source = read("docs/ARCHITECTURE.md");
    let section = {
        let start = source.find("## 1а.").expect("раздел «Где живёт механика» есть");
        let rest = &source[start..];
        let end = rest.find("\n## 2. ").expect("за §1а идёт §2");
        rest[..end].to_string()
    };
    let mut problems = Vec::new();
    for token in section.split('`').skip(1).step_by(2) {
        let Some(after_crate) = token.strip_prefix("tn-") else {
            continue;
        };
        let Some((crate_tail, rest)) = after_crate.split_once("/src/") else {
            continue;
        };
        let krate = format!("tn-{crate_tail}");
        let (files_part, symbol) = match rest.split_once("::") {
            Some((files, symbol)) => (files, Some(symbol)),
            None => (rest, None),
        };
        let files: Vec<String> = match (files_part.find('{'), files_part.find('}')) {
            (Some(open), Some(close)) if close > open => {
                let prefix = &files_part[..open];
                let suffix = &files_part[close + 1..];
                files_part[open + 1..close]
                    .split(',')
                    .map(|variant| format!("{prefix}{}{suffix}", variant.trim()))
                    .collect()
            }
            _ => vec![files_part.to_string()],
        };
        for file in files {
            let path = root().join("crates").join(&krate).join("src").join(&file);
            if !path.exists() {
                problems.push(format!("{krate}/src/{file} — файла нет"));
            }
        }
        if let Some(symbol) = symbol.filter(|symbol| !symbol.is_empty()) {
            let mut text = String::new();
            collect_sources(&root().join("crates").join(&krate).join("src"), &mut text);
            if !text.contains(symbol) {
                problems.push(format!("{krate}: структуры `{symbol}` нет в исходниках"));
            }
        }
    }
    problems.sort();
    problems.dedup();
    assert!(
        problems.is_empty(),
        "карта механики уводит в пустоту:\n{}\n\
         Файл или структура названы по-старому — поправьте адрес в ARCHITECTURE.md §1а.",
        problems.join("\n")
    );
}

/// Архив — место закрытых. Карточка, уехавшая в `archive/`, обязана быть `[x]`: иначе «закрыто» и «лежит
/// в архиве» расходятся, и переоткрывать нечего — файл уже спрятан от агента.
#[test]
fn a_carded_file_in_the_archive_is_closed() {
    let mut loose = Vec::new();
    let dir = root().join("archive");
    if dir.is_dir() {
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .expect("archive/ читается")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let is_card = name.starts_with("fm-") || name.starts_with("f3-") || name.starts_with("f4-");
            if !is_card || !name.ends_with(".md") {
                continue;
            }
            let text = read(&format!("archive/{name}"));
            if !text.contains("**Статус:** [x]") {
                loose.push(name);
            }
        }
    }
    assert!(
        loose.is_empty(),
        "в archive/ лежит незакрытая карточка: {}\n\
         Переоткрытие — вернуть файл в tasks/ со статусом `[ ]` и строкой `**Переоткрыта:**`.",
        loose.join(", ")
    );
}

// --------------------------------------------------- клавиши меню окна и `KEYS.md`
//
// `FM-59`, п. 2: «у каждого пункта меню с клавишей она есть в `KEYS.md`». До этого
// теста связь держалась на памяти: движок меню окна (chord в `tn_core::winmenu`)
// и карта клавиш (`tn_core::keys`) жили отдельно от документа, и пункт с клавишей,
// которой в `KEYS.md` нет, никто не ловил.
//
// Формат документа — **строчные через `+`**: `alt+up`, `ctrl+/`, `ctrl+=`, `shift+n`.
// Машинная запись карты — дефисы: `alt-up`, `ctrl-/`. Мост между ними — одна
// функция (`chord_as_written_in_the_key_map`), чтобы формат документа не
// расползался по тесту.

/// Тело функции `fn <signature>` от `{` до парной `}` — тот же приём, что в `ui_rules`.
fn fn_body<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("не найдена сигнатура `{signature}`"));
    let rest = &source[start..];
    let open = rest
        .find('{')
        .unwrap_or_else(|| panic!("у `{signature}` нет тела"));
    let mut depth = 0usize;
    for (offset, ch) in rest[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[open..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("незакрытое тело функции `{signature}`");
}

/// Машинная запись → вид документа: `ctrl-shift-m` → `ctrl+shift+m`, `ctrl--` → `ctrl+-`,
/// `escape` → `escape`, `f5` → `f5`. Всё строчными: `KEYS.md` пишет так.
fn chord_as_written_in_the_key_map(chord: &str) -> String {
    chord.replace("--", "-minus").split('-').collect::<Vec<_>>().join("+").replace("minus", "-")
}

/// Клавиши пунктов меню окна: только машинная запись сочетания (`ctrl-f`, `f5`).
/// Подписи без дефиса (`A`, `n`, `F`) и номера режимов (`1`…`5`), нумерация чужих
/// инструментов (`(1253)`; в исходнике это `chord: "(1253)"`, но скобки отрезаны
/// до разбора) и двери (`transform sort`, с пробелом) — не карта.
fn window_menu_chords(menu: &str) -> std::collections::BTreeSet<String> {
    let mut chords = std::collections::BTreeSet::new();
    for piece in menu.split("chord:").skip(1) {
        let Some(text) = piece.trim_start().strip_prefix('"') else {
            continue;
        };
        let Some(end) = text.find('"') else { continue };
        let chord = &text[..end];
        if chord.contains(' ') || chord.starts_with('(') || chord.is_empty() {
            continue;
        }
        if !chord.contains('-') && chord.chars().count() <= 1 {
            continue;
        }
        chords.insert(chord.to_string());
    }
    chords
}

#[test]
fn every_window_menu_key_is_written_in_the_key_map_document() {
    let menu = read("crates/tn-core/src/winmenu.rs");
    let keys_doc = read("docs/KEYS.md").to_lowercase();
    let chords = window_menu_chords(&menu);
    assert!(
        chords.len() > 20,
        "разбор меню окна сломался: нашлось {} клавиш, ожидалось больше двадцати",
        chords.len()
    );

    // Подпись вида `Ctrl+F` в документе тоже считается — там, где таблица ведёт
    // человеком, а не картой (§7а и выше).
    let mut missing = Vec::new();
    for chord in &chords {
        let written = chord_as_written_in_the_key_map(chord);
        let human = written
            .split('+')
            .map(|part| match part {
                "ctrl" => "Ctrl".to_string(),
                "alt" => "Alt".to_string(),
                "shift" => "Shift".to_string(),
                other => other.to_ascii_uppercase(),
            })
            .collect::<Vec<_>>()
            .join("+");
        // Документ знает оба вида: дефисы в таблицах-картах (`ctrl-shift-a`) и
        // `+` в тексте раздела окна (`ctrl+shift+a`).
        let dashed = chord.to_lowercase();
        if !keys_doc.contains(&written)
            && !keys_doc.contains(&human.to_lowercase())
            && !keys_doc.contains(&dashed)
        {
            missing.push(format!("{chord} ({written})"));
        }
    }
    assert!(
        missing.is_empty(),
        "пункт меню окна обещает клавишу, которой нет в `docs/KEYS.md`: {}\n\
         Клавиша меню и карта клавиш обязаны совпадать (`FM-59`, п. 2): \
         либо клавиша в карту и документ, либо пункт без клавиши.",
        missing.join(", ")
    );
}

/// Обратная сторона: команда, у которой в карте есть клавиша, обязана быть
/// записана в `KEYS.md`. Иначе карта молча разойдётся с документом, по которому
/// человек ищет клавишу.
#[test]
fn every_bound_command_is_written_in_the_key_map_document() {
    let source = read("crates/tn-core/src/keys.rs");
    let keys_doc = read("docs/KEYS.md").to_lowercase().replace("\\\\", "\\");
    // Привязки — одна функция-список: `default_bindings`, её и разбираем.
    let map = fn_body(&source, "fn default_bindings()");
    let mut missing = Vec::new();
    let mut seen = 0usize;
    for line in map.lines() {
        let Some(rest) = line.split("bind(").nth(1) else {
            continue;
        };
        let Some(chord) = rest.trim_start().strip_prefix('"').and_then(|r| r.split('"').next())
        else {
            continue;
        };
        let Some(command) = rest.split("Command::").nth(1) else {
            continue;
        };
        let command = command
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        if command.is_empty() {
            continue;
        }
        seen += 1;
        let chord = chord.replace("\\\\", "\\");
        let written = chord_as_written_in_the_key_map(&chord);
        // Команда названа словом (`Refresh`) или клавишей в документе (`ctrl+r`).
        if !keys_doc.contains(&command.to_lowercase())
            && !keys_doc.contains(&written)
            && !keys_doc.contains(&chord.to_lowercase())
        {
            missing.push(format!("{chord} → {command}"));
        }
    }
    assert!(seen > 50, "разбор карты клавиш сломался: {seen} привязок");
    // Документ пишет серии диапазоном: `ctrl-1`…`ctrl-4` — одна запись на четыре
    // привязки. Тест обязан понимать серию, иначе он требует расписывать каждый
    // алиас отдельной строкой (а документ этого не делает намеренно, §4).
    let in_series = |chord: &str| -> bool {
        let Some((prefix, last)) = chord.rsplit_once('-') else {
            return false;
        };
        let Ok(last) = last.parse::<u32>() else {
            return false;
        };
        for first in 1..=last {
            let series = format!("`{prefix}-{first}`…`{prefix}-");
            if let Some(at) = keys_doc.find(&series) {
                let tail = &keys_doc[at + series.len()..];
                let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
                if digits.parse::<u32>().is_ok_and(|end| end >= last) {
                    return true;
                }
            }
        }
        false
    };
    let ranged: Vec<String> = missing
        .into_iter()
        .filter(|entry| {
            let Some((chord, _)) = entry.split_once(" → ") else {
                return true;
            };
            !in_series(chord)
        })
        .collect();
    assert!(
        ranged.is_empty(),
        "клавиша привязана, но не названа в `docs/KEYS.md`: {}\n\
         Карта (`crates/tn-core/src/keys.rs`) и документ — один источник истины (`FM-59`, п. 2).",
        ranged.join(", ")
    );
}

// ---------------------------------------------------------------------------
// Неверная кодировка текста: мохибейк
// ---------------------------------------------------------------------------

/// **Мохибейк: русский текст, дважды перекодированный, читается как «РєРЅРѕРїРєР°».**
///
/// Появляется, когда utf-8 текст один раз перекодировали в cp1251 и снова прочитали
/// как utf-8. Внешне — «просто странные буквы», но последствие серьёзное: русский
/// `grep` по такому файлу ничего не находит, а поиск по документации и коду молча врёт.
/// В заходе 123 так нашлись 18 строк в `tn-ui`, которых не видел ни один поиск.
///
/// Тест ничего не чинит — он **не даёт появиться снова**.
#[test]
fn no_file_carries_cp1251_double_encoded_russian_text() {
    let mut broken: Vec<String> = Vec::new();
    let mut checked = 0usize;
    for path in source_files() {
        let Ok(text) = fs::read_to_string(&path) else {
            // Не-utf-8 файл: его читает другой сторож, здесь он не «мохибейк».
            continue;
        };
        checked += 1;
        for (line, content) in text.lines().enumerate() {
            if let Some(recovered) = unmojibake(content) {
                let shown = path.strip_prefix(root()).unwrap_or(path.as_path());
                broken.push(format!(
                    "{}:{} — читалось бы как «{}»",
                    shown.display(),
                    line + 1,
                    recovered.trim().chars().take(60).collect::<String>()
                ));
            }
        }
    }
    assert!(checked > 100, "обход репозитория сломался: {checked} файлов");
    assert!(
        broken.is_empty(),
        "русский текст дважды перекодирован (utf-8 → cp1251 → utf-8) — его не найдёт поиск:\n  {}\n\
         Лечится обратным проходом: cp1251-байты → utf-8. Сторож — `FM-59`, заход 123.",
        broken.join("\n  ")
    );
}

/// Все текстовые файлы репозитория, которые стоит проверять: код, документы, карточки,
/// скрипты. Каталоги сборки и `.git` пропускаются — там чужие байты.
fn source_files() -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        ".git", "target", "node_modules", "archive", ".arena",
    ];
    const EXT: &[&str] = &["rs", "md", "toml", "sh", "py", "txt"];
    let mut out = Vec::new();
    let mut stack = vec![root()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if SKIP.contains(&name.as_str()) {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ok = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| EXT.contains(&ext));
            if ok {
                out.push(path);
            }
        }
    }
    out
}

/// Обратный проход «двойной перекодировки»: строка, которая **осмысленно** читается как
/// cp1251-байты, записанные в utf-8. `None` — обычная строка.
///
/// Проверка нарочно строгая, чтобы не ругаться на нормальный текст: нужно минимум два
/// знака «Р/С» (признак кириллицы, прочитанной как latin-1) и хотя бы два русских слова
/// после восстановления.
fn unmojibake(line: &str) -> Option<String> {
    // Быстрый отсев: мохибейк почти всегда начинается с «Р»/«С» — это cp1251-байты
    // `0xD0`/`0xD1`, с которых начинается любой двухбайтовый utf-8 кириллицы.
    if line.matches(&['Р', 'С'][..]).count() < 2 {
        return None;
    }
    let mut bytes = Vec::with_capacity(line.len());
    for ch in line.chars() {
        // Каждый символ мохибейка — ровно один cp1251-байт: `Р` → 0xD0, `є` → 0xBA.
        bytes.push(byte_for(ch)?);
    }
    let recovered = String::from_utf8(bytes).ok()?;
    // Восстановление обязано дать **осмысленный русский текст**, а не мешанину:
    // иначе каждая строка с латинскими «с» и «р» ложно считалась бы поломанной.
    let letters = recovered.chars().filter(|ch| ch.is_alphabetic()).count();
    let cyrillic = recovered
        .chars()
        .filter(|ch| ch.is_alphabetic() && !ch.is_ascii())
        .count();
    (letters >= 3 && cyrillic * 10 >= letters * 8).then_some(recovered)
}

/// Unicode → байт cp1251.
///
/// Обычный путь — обратное кодирование (`Р` → 0xD0). Если пары нет, но код меньше
/// `0x100`, значит это и есть байт (`U+0098` — cp1251-байт `0x98`: у него нет
/// Unicode-пары, и мохибейк сохраняет его числом).
fn byte_for(ch: char) -> Option<u8> {
    // Знаки cp1251, которые не покрываются ни ASCII, ни диапазонами А-Я/а-я.
    // Таблица снята с самой таблицы cp1251 (`bytes([b]).decode("cp1251")`), а не
    // набрана по памяти — в первой версии три кода стояли на чужих местах, и
    // «кнопка» восстанавливалась как «кнозка».
    const TABLE: &[(char, u8)] = &[
        ('\u{0402}', 0x80), // Ђ
        ('\u{0403}', 0x81), // Ѓ
        ('\u{201A}', 0x82), // ‚
        ('\u{0453}', 0x83), // ѓ
        ('\u{201E}', 0x84), // „
        ('\u{2026}', 0x85), // …
        ('\u{2020}', 0x86), // †
        ('\u{2021}', 0x87), // ‡
        ('\u{20AC}', 0x88), // €
        ('\u{2030}', 0x89), // ‰
        ('\u{0409}', 0x8A), // Љ
        ('\u{2039}', 0x8B), // ‹
        ('\u{040A}', 0x8C), // Њ
        ('\u{040C}', 0x8D), // Ќ
        ('\u{040B}', 0x8E), // Ћ
        ('\u{040F}', 0x8F), // Џ
        ('\u{0452}', 0x90), // ђ
        ('\u{2018}', 0x91), // ‘
        ('\u{2019}', 0x92), // ’
        ('\u{201C}', 0x93), // “
        ('\u{201D}', 0x94), // ”
        ('\u{2022}', 0x95), // •
        ('\u{2013}', 0x96), // –
        ('\u{2014}', 0x97), // —
        ('\u{2122}', 0x99), // ™
        ('\u{0459}', 0x9A), // љ
        ('\u{203A}', 0x9B), // ›
        ('\u{045A}', 0x9C), // њ
        ('\u{045C}', 0x9D), // ќ
        ('\u{045B}', 0x9E), // ћ
        ('\u{045F}', 0x9F), // џ
        ('\u{040E}', 0xA1), // Ў
        ('\u{045E}', 0xA2), // ў
        ('\u{0408}', 0xA3), // Ј
        ('\u{0490}', 0xA5), // Ґ
        ('\u{0401}', 0xA8), // Ё
        ('\u{0404}', 0xAA), // Є
        ('\u{0407}', 0xAF), // Ї
        ('\u{0406}', 0xB2), // І
        ('\u{0456}', 0xB3), // і
        ('\u{0491}', 0xB4), // ґ
        ('\u{0451}', 0xB8), // ё
        ('\u{2116}', 0xB9), // №
        ('\u{0454}', 0xBA), // є
        ('\u{0458}', 0xBC), // ј
        ('\u{0405}', 0xBD), // Ѕ
        ('\u{0455}', 0xBE), // ѕ
        ('\u{0457}', 0xBF), // ї
    ];
    if let Some((_, byte)) = TABLE.iter().find(|(known, _)| *known == ch) {
        return Some(*byte);
    }
    let code = ch as u32;
    // Обычная кириллица и ASCII: cp1251-байт считается по таблице диапазонов.
    match ch {
        '\u{0410}'..='\u{042F}' => Some(0xC0 + (code - 0x0410) as u8), // А-Я
        '\u{0430}'..='\u{044F}' => Some(0xE0 + (code - 0x0430) as u8), // а-я
        'Ё' => Some(0xA8),
        'ё' => Some(0xB8),
        _ if code < 0x100 => Some(code as u8),
        _ => None,
    }
}

/// **Сторож проверяет сам себя.** Без этого он мог бы «зеленеть», ничего не находя:
/// первая версия таблицы ставила `п` на чужой байт и восстанавливала «кнозка».
#[test]
fn the_mojibake_detector_finds_and_recovers_a_planted_line() {
    // «Иконка кнопки тулбара правки» своими utf-8 байтами, прочитанными как cp1251.
    let broken = "\u{0420}\u{0098}\u{0420}\u{0454}\u{0420}\u{0455}\u{0420}\u{0405}\u{0420}\u{0454}\u{0420}\u{00B0}\u{0020}\u{0420}\u{0454}\u{0420}\u{0405}\u{0420}\u{0455}\u{0420}\u{0457}\u{0420}\u{0454}\u{0420}\u{0451}";
    assert_eq!(
        unmojibake(broken).as_deref(),
        Some("Иконка кнопки"),
        "детектор обязан восстановить смысл, а не просто «что-то»"
    );
    // Нормальные строки не должны считаться поломанными: иначе сторож бесполезен,
    // его отключат, и настоящий мохибейк проедет вместе с ним.
    for fine in [
        "/// Иконка кнопки тулбара правки из набора темы.",
        "    let cursors = rows.iter().map(|row| row.cursor).collect();",
        "| Снять всё выделение | `ctrl-shift-a` | TC | M3 |",
    ] {
        assert_eq!(unmojibake(fine), None, "нормальная строка: {fine}");
    }
}

/// **`FM-59`, дыра 4: у каждого пункта меню есть клавиша, и она записана в `KEYS.md`.**
///
/// Меню панелей рисуется из карты (`KeyMap::primary_label` → `menu::render_view`), поэтому
/// подпись и поведение врать не могут по отдельности — но могут разойтись с **документом**:
/// человек ищет клавишу в `KEYS.md`, а меню показывает другую. Тест сверяет обе стороны, и
/// заодно требует, чтобы пункт без привязки честно рисовался без клавиши, а не с пустотой.
#[test]
fn every_panel_menu_key_is_written_in_the_key_map_document() {
    use tn_core::keys::KeyMap;
    use tn_core::menu;

    let map = KeyMap::default_map();
    let keys_doc = read("docs/KEYS.md").to_lowercase().replace("\\\\", "\\");

    // Каждая подпись, которую меню способно показать, обязана быть в документе.
    let mut missing = Vec::new();
    let mut with_keys = 0usize;
    let mut without_keys = 0usize;
    for command in menu_commands() {
        match map.primary_label(command) {
            Some(label) => {
                with_keys += 1;
                // `ctrl-\` в документе пишется машинной записью — трогать его не надо,
                // а в подписи он же с плюсом. Сравниваем обе формы.
                let written = chord_as_written_in_the_key_map(&label.to_lowercase());
                let human = written
                    .split('+')
                    .map(|part| match part {
                        "ctrl" => "Ctrl".to_string(),
                        "alt" => "Alt".to_string(),
                        "shift" => "Shift".to_string(),
                        other => other.to_ascii_uppercase(),
                    })
                    .collect::<Vec<_>>()
                    .join("+")
                    .to_lowercase();
                // Документ знает обе записи: машинную (`ctrl-shift-a`) и подпись (`Ctrl+Shift+A`).
                // Обратный слэш (`Ctrl+\`) пишется одинаково в обеих — без особого случая.
                let dashed = label.to_lowercase().replace('+', "-");
                if !keys_doc.contains(&written)
                    && !keys_doc.contains(&human)
                    && !keys_doc.contains(&dashed)
                {
                    missing.push(format!("{} ({label})", menu::title(command)));
                }
            }
            None => without_keys += 1,
        }
    }
    assert!(
        with_keys > 20,
        "у главного меню почти не осталось клавиш: {with_keys} — карта сломалась"
    );
    assert!(
        missing.is_empty(),
        "пункт меню подписан клавишей, которой нет в `docs/KEYS.md`: {}\n\
         Подпись меню и документ обязаны совпадать (`FM-59`, дыра 4).",
        missing.join(", ")
    );

    // Пункт без клавиши рисуется без клавиши — не с пустой скобкой и не с чужим текстом:
    // «меню обещает клавишу, которой нет» начинается ровно с такой строки.
    let no_key = menu_commands()
        .into_iter()
        .find(|command| map.primary_label(*command).is_none())
        .expect("в меню есть пункты без клавиши — иначе проверка ниже пустая");
    let mut drawn = None;
    for section in 0..menu::SECTIONS.len() {
        for line in menu::render_view(&map, section, usize::MAX) {
            if line.title == menu::title(no_key) && !line.header {
                drawn = Some(line.key.clone());
            }
        }
    }
    assert_eq!(
        drawn,
        Some(None),
        "пункт без привязки нарисован без клавиши: {:?}",
        menu::title(no_key)
    );
    assert!(without_keys > 0, "такие пункты в меню есть: {without_keys}");
}

/// Все команды, которые главное меню показывает пунктами (без заголовков разделов).
fn menu_commands() -> Vec<tn_core::command::Command> {
    use tn_core::menu::{MenuEntry, SECTIONS};
    let mut out = Vec::new();
    for section in SECTIONS {
        for entry in section.entries {
            if let MenuEntry::Item(command) = entry {
                out.push(*command);
            }
        }
    }
    out
}

/// **Обратная сторона предыдущего правила: дверь протокола обязана быть в `HEADLESS.md`.**
///
/// Сторож выше ловит документ, обещающий удалённую команду. Этот — код, который
/// завёл дверь и промолчал: агент про такую дверь не узнает никогда, потому что
/// читает он документ, а не исходник. Именно так пропала `spoken` (`FM-59`, дыра 5):
/// дверь написана, тест есть, а в документе её нет.
///
/// Смотрим только **верхний уровень** `match command` (`cd`, `state`, `spoken`…):
/// подкоманды (`view auto-scroll`, `menu next-section`) живут внутри своих строк и
/// проверяются предыдущим правилом со стороны документа.
#[test]
fn every_protocol_door_in_the_code_is_written_in_the_docs() {
    let doc = read("docs/HEADLESS.md");
    let mut source = String::new();
    collect_sources(&root().join("crates/tn-tui/src"), &mut source);

    // Верхний уровень: восемь пробелов отступа и строковый литерал перед `=>`.
    // Глубина важна: подкоманды сидят глубже, и их сюда пускать нельзя.
    let mut doors: BTreeSet<String> = BTreeSet::new();
    for line in source.lines() {
        let Some(rest) = line.strip_prefix("        \"") else {
            continue;
        };
        let Some(close) = rest.find('"') else {
            continue;
        };
        let door = &rest[..close];
        // Дверь — слово: в подкомандах тоже бывают литералы, но с отступом глубже.
        if door.is_empty() || !door.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
            continue;
        }
        if line.contains("=>") {
            doors.insert(door.to_string());
        }
    }
    assert!(
        doors.len() > 50,
        "разбор дверей сломался: нашлось {} — ожидалось больше полусотни",
        doors.len()
    );

    let missing: Vec<String> = doors
        .iter()
        .filter(|door| !doc.contains(&format!("`{door}")))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "дверь протокола есть в коде, но её нет в `docs/HEADLESS.md`: {}\n\
         Агент читает документ, а не исходник: неописанная дверь для него не существует (`FM-59`).",
        missing.join(", ")
    );
}

/// **`SMOKE.md` не называет числа проверок, которое устареет после первой правки.**
///
/// Повод: документ дважды обещал «39 сценариев», а `scripts/smoke.sh` к заходу 127
/// делал 279 проверок — журнал захода 121 писал «smoke 277/0». Число в прозе живёт
/// своей жизнью и врёт молча: человек читает «39», видит 279 строк «ок» и не знает,
/// чему верить. Правило простое: **счёт принадлежит скрипту**, документ говорит
/// «проверки» и не подставляет арифметику.
#[test]
fn the_smoke_doc_does_not_promise_a_stale_number_of_checks() {
    let doc = read("docs/SMOKE.md");
    let script = read("scripts/smoke.sh");

    // В самом деле ли в скрипте столько проверок — иначе правило охраняет пустоту.
    let checks = script.matches("expect '").count() + script.matches("expect_not '").count();
    assert!(
        checks > 100,
        "разбор `smoke.sh` сломался: нашлось {checks} проверок"
    );

    // Ищем в прозе документа обещание числа проверок.
    let mut stale = Vec::new();
    for (number, line) in doc.lines().enumerate() {
        let lower = line.to_lowercase();
        if !(lower.contains("сценари") || lower.contains("проверок")) {
            continue;
        }
        // «279 проверок», «39 сценариев» — число рядом со словом о проверках.
        let words: Vec<&str> = lower.split_whitespace().collect();
        for pair in words.windows(2) {
            let (count, noun) = (pair[0].trim_matches(|c: char| !c.is_ascii_digit()), pair[1]);
            if count.is_empty() || !count.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if noun.starts_with("сценари") || noun.starts_with("проверок") {
                stale.push(format!("строка {}: {line}", number + 1));
            }
        }
    }
    assert!(
        stale.is_empty(),
        "`docs/SMOKE.md` называет число проверок — оно устареет после первой правки скрипта \
         (сейчас {checks}): {}\n\
         Счёт живёт в `scripts/smoke.sh`; документ говорит «проверки протокола» без числа.",
        stale.join("; ")
    );
}

/// **Таблица приёмки движка называет каждый тест `tn-fs/tests/ops.rs`.**
///
/// `FS-SAFETY.md` §9 называет себя приёмкой движка, а отставала от файла: при 22 тестах
/// в таблице было 10, и двенадцать защит — «нет прав не значит свободно», порча того же
/// размера, права `0555` при копировании — в документе не значились вовсе. Защита,
/// которую не назвали, не считается обещанной: её снимут и не заметят.
///
/// Правило читает **имена** из файла и имена из таблицы. Мутация, которая краснеет:
/// новый `#[test]` без строки в §9.
#[test]
fn the_safety_table_names_every_test() {
    let source = read("crates/tn-fs/tests/ops.rs");
    let doc = read("docs/FS-SAFETY.md");

    // Тесты — только на верхнем уровне файла: у вложенных `mod` своё дело.
    let mut tests = Vec::new();
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim() != "#[test]" {
            continue;
        }
        // Ближайшая строка `fn` после `#[test]`: между ними бывают атрибуты.
        for next in lines.by_ref() {
            let trimmed = next.trim_start();
            if let Some(name) = trimmed.strip_prefix("fn ") {
                let name = name.split('(').next().unwrap_or("").trim();
                tests.push(name.to_string());
                break;
            }
            if !trimmed.starts_with('#') && !trimmed.starts_with("//") {
                break;
            }
        }
    }
    assert!(
        tests.len() > 15,
        "разбор `ops.rs` сломался: нашлось {} тестов",
        tests.len()
    );

    // Границы §9: от заголовка до следующего раздела.
    let start = doc
        .find("## 9. Что обязано быть покрыто тестами")
        .expect("в FS-SAFETY есть §9");
    let rest = &doc[start..];
    let end = rest[3..].find("\n## ").map(|i| i + 3).unwrap_or(rest.len());
    let section = &rest[..end];

    let missing: Vec<&String> = tests
        .iter()
        .filter(|test| !section.contains(&format!("`{test}`")) && !section.contains(test.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "в `ops.rs` есть тесты, которых нет в таблице §9 `FS-SAFETY.md`: {}\n\
         Таблица — приёмка движка: неназванная защита не обещана и её снимут молча.",
        missing
            .iter()
            .map(|test| test.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

/// **Число тестов `ops.rs` одно на все документы — или его нет вовсе.**
///
/// Заход 127 нашёл «11 тестов» в трёх местах (`FS-SAFETY.md` §9, `GAPS.md`, `INVARIANTS.md`)
/// при 23 в файле, а `PLAN.md` ссылался на «11 тестов §9». Число, размноженное по
/// документам, стареет в каждом по отдельности: один поправили, два забыли — и человек
/// читает три разных ответа на вопрос «что проверяет движок».
///
/// Правило: если документ называет число рядом со словом «тест» и упоминает `ops.rs`,
/// оно обязано совпасть с файлом. `PORT.md` не в счёте: там тесты **источника** PR,
/// а не наши, и это названо в реестре исключений.
#[test]
fn the_number_of_ops_tests_is_the_same_in_every_document() {
    let source = read("crates/tn-fs/tests/ops.rs");
    let real = source.lines().filter(|line| line.trim() == "#[test]").count();
    assert!(real > 15, "разбор `ops.rs` сломался: {real} тестов");

    const EXEMPT: &[&str] = &["PORT.md", "JOURNAL.md", "PLAN-archive.md"];
    let mut stale = Vec::new();
    let docs = root().join("docs");
    for entry in fs::read_dir(&docs).expect("docs/ читается").flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.extension().is_none_or(|ext| ext != "md") || EXEMPT.contains(&name.as_str()) {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        for (number, line) in text.lines().enumerate() {
            // Интересует только строка, где число стоит рядом с «тест» И упомянут `ops.rs`.
            if !line.contains("ops.rs") || !line.contains("тест") {
                continue;
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            for pair in words.windows(2) {
                let digits: String = pair[0].chars().filter(char::is_ascii_digit).collect();
                if digits.is_empty() || !pair[1].starts_with("тест") {
                    continue;
                }
                if digits.parse::<usize>().ok() != Some(real) {
                    stale.push(format!(
                        "{name}:{} — «{} {}» при {real} в файле",
                        number + 1,
                        digits,
                        pair[1]
                    ));
                }
            }
        }
    }
    assert!(
        stale.is_empty(),
        "документ называет не то число тестов `ops.rs`: {}\n\
         Счёт называет файл: одна правка в `ops.rs` — и все документы за ней.",
        stale.join("; ")
    );
}

/// **Реестр переноса называет только то, что есть в дереве.**
///
/// `PORT.md` — не история, а **вход в работу**: по нему решают, что ещё брать из первой
/// версии. Заход 127 нашёл там два вида лжи. Первый: путь или символ, которого в дереве
/// нет — `write_bytes_atomically` переименовали в `_checked`, когда появилась сверка
/// (`FM-60`), а реестр продолжал звать старое имя. Второй, опаснее: §2 «переносить
/// дальше» перечислял P0–P4, а в архиве сверки все пять помечены «сделано» — человек
/// пошёл бы переносить то, что уже работает, и сделал бы вторую правду (I16).
///
/// Правило проверяет обе стороны: путь из `crates/…` существует, а `fn name` из текста
/// находится в исходниках.
#[test]
fn the_port_registry_only_names_things_that_exist() {
    let doc = read("docs/PORT.md");
    let mut source = String::new();
    collect_sources(&root().join("crates"), &mut source);

    // 1. Пути: документ пишет наш путь без `crates/` (`tn-fs/src/textfile.rs`), путь первой
    // версии — `fm-…`; проверяются только наши: `tn-<crate>/src/…`. Файл обязан быть
    // назван: `tn-fs/src/…` — обещание без имени, а не проверяемое утверждение.
    let mut missing_paths = Vec::new();
    for line in doc.lines() {
        for piece in line.split('`').skip(1).step_by(2) {
            let path = piece.trim();
            let Some(rest) = path.strip_prefix("tn-") else {
                continue;
            };
            if !rest.contains("/src/") {
                continue;
            }
            if !path.ends_with(".rs") {
                missing_paths.push(format!("{path} (нет имени файла)"));
                continue;
            }
            let candidate = format!("crates/{path}");
            if !root().join(&candidate).is_file() {
                missing_paths.push(candidate);
            }
        }
    }
    assert!(
        missing_paths.is_empty(),
        "`PORT.md` называет пути, которых нет в дереве: {}\n\
         Путь переехал или файл переименован — реестр обязан знать новое имя.",
        missing_paths.join(", ")
    );

    // 2. Функции: имя в кавычках, похожее на функцию (`write_bytes_atomically_checked`,
    // `scan_branch`, `viewer_image`) или на метод (`Pane::summary`), обязано найтись.
    // Именно на этом реестр соврал: `write_bytes_atomically` переименовали, а имя осталось.
    //
    // Имя первой версии (`validate_name` → `names::check_name`) — не ложь, а объяснение
    // замены: такие куски стоят в строке со стрелкой «→», и строка это говорит вслух.
    let mut missing_fns = Vec::new();
    for line in doc.lines() {
        let explains_replacement = line.contains('→');
        for piece in line.split('`').skip(1).step_by(2) {
            if explains_replacement {
                continue;
            }
            let piece = piece.trim();
            // Метод: `Pane::summary` — проверяем последнее звено.
            let name = piece.rsplit("::").next().unwrap_or(piece);
            // Только «функциональные» имена: нижний регистр с подчёркиваниями.
            // `FM-60`, пути и имена файлов отсеиваются сами.
            let looks_like_fn = name.len() > 6
                && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && name.contains('_');
            if !looks_like_fn {
                continue;
            }
            // Зависимость (`serde_json`) — не функция. Случай назван, а не угадан.
            if ["serde_json", "crc32fast", "toml", "notify", "gpui-kit"].contains(&name) {
                continue;
            }
            // Имя живёт в `fn name` или в вызове `name(` — и граница слова обязательна:
            // `fn write_bytes_atomically` входит в `fn write_bytes_atomically_checked`,
            // и проверка «содержит» пропускала бы переименование, ради которого он и написан.
            let defined = source.contains(&format!("fn {name}("))
                || source.contains(&format!("fn {name}<"))
                || source.contains(&format!("fn {name}\n"))
                || source.contains(&format!("fn {name} "));
            let called = source.contains(&format!("{name}("));
            if !defined && !called {
                missing_fns.push(piece.to_string());
            }
        }
    }
    assert!(
        missing_fns.is_empty(),
        "`PORT.md` называет функции или методы, которых нет: {}\n\
         Имя переименовали — реестр обязан знать новое (так пропало `write_bytes_atomically`).",
        missing_fns.join(", ")
    );

    // 3. §2 не обещает «переносить дальше» то, что архив называет сделанным.
    let backlog = read("archive/port-backlog.md");
    let done = backlog.matches("**сделано").count();
    let promised = doc.matches("| P").count();
    assert!(
        !(promised > 0 && done >= 5 && !doc.contains("Очередь пуста")),
        "`PORT.md` §2 перечисляет пункты переноса, а архив говорит, что сделано {done}:\n\
         реестр обязан показывать сделанное, а не очередь, которой нет (I16: одна правда)."
    );
}

/// **Живой `GAPS.md` не отстаёт от кода.**
///
/// `GAPS.md` — три вида строк, и проверять можно только средний. История закрытого (§1в–1к)
/// и аудиты чужих прогонов — записи о том, что было: их не переписывают, `tn-fs/src/text.rs`
/// там назван потому, что его удалили. А вот §1 «взято (работает)», §2 «в плане» и раздел
/// про корзину — **обещания**: человек читает их как «так и есть».
///
/// Заход 128 нашёл в них три расхождения: палитра называлась «модель есть, панели нет (P2)»
/// при подключённой полосе `color_strip`; закрытие предупреждения recovery (`FM-62`)
/// числилось несделанным, хотя дверь `recovery dismiss` и диалог `confirm-recovery-dismiss`
/// стоят в коде с заходом 85; абзац про корзину слал за юнит-тестом кодирования в
/// `tests/trash.rs`, а он в `src/trashbin.rs`. Все три — одна болезнь: документ писали
/// раньше, код догнал, а отметку не поставили (I16: одна правда).
///
/// Правило не судит историю: проверяются пути `crates/…rs`, голые `tn-…/src/…` и имена
/// в бэктиках, похожие на функцию, — в живых разделах до `## 1в–1к`.
#[test]
fn the_live_part_of_gaps_only_promises_what_the_code_has() {
    let doc = read("docs/GAPS.md");
    let mut source = String::new();
    collect_sources(&root().join("crates"), &mut source);

    // Границы живого. Первая часть — реестр решений: §1, §1б, §2, §3, §4, §1л.
    // Вторая — «Корзина: отправка и возврат сделаны»: это обещание «работает», хотя оно
    // и стоит ниже исторического заголовка §1в–1к. История начинается там, где пошли
    // отчёты о чужих прогонах и слияниях («Проверка по исходнику после отчёта PR #1–#4»,
    // заходы 106–123): это записи о том, что было, их переписывать нельзя.
    let registry_end = doc
        .find("## 1в–1к. История закрытого и аудиты")
        .expect("в GAPS есть раздел «1в–1к» — граница реестра");
    let registry = &doc[..registry_end];
    let basket_start = doc
        .find("## Корзина: отправка и возврат сделаны")
        .expect("в GAPS есть раздел про корзину");
    let basket_rest = &doc[basket_start + 3..];
    let basket_end = basket_start
        + 3
        + basket_rest.find("\n## ").map(|at| at + 1).unwrap_or(basket_rest.len());
    let basket = &doc[basket_start..basket_end];
    let live = format!("{registry}\n{basket}");
    let live = live.as_str();

    // §3 «Отвергнуто» — не обещания, а причины отказа: `uniform_list`, `Vault`, `FxHashMap`
    // названы там ровно потому, что их нет. Проверять их на существование — читать «нет»
    // как «есть». Вырезаем раздел целиком; остальное — живые обещания.
    let (before_rejected, after) = live
        .split_once("## 3. Отвергнуто")
        .expect("в GAPS есть §3 «Отвергнуто»");
    let refused_end = after.find("\n## ").unwrap_or(after.len());
    let mut promised = String::from(before_rejected);
    promised.push_str(&after[refused_end..]);
    let live = promised.as_str();

    // 1. Пути: `crates/…rs` и голый `tn-…/src/….rs` обязаны существовать.
    let mut missing_paths = Vec::new();
    for line in live.lines() {
        for piece in line.split('`').skip(1).step_by(2) {
            let path = piece.trim();
            let candidate = if path.starts_with("crates/") && path.ends_with(".rs") {
                path.to_string()
            } else if path.starts_with("tn-") && path.contains("/src/") && path.ends_with(".rs") {
                format!("crates/{path}")
            } else {
                continue;
            };
            if !root().join(&candidate).is_file() {
                missing_paths.push(candidate);
            }
        }
    }
    assert!(
        missing_paths.is_empty(),
        "живой `GAPS.md` называет несуществующие пути: {}\n\
         Файл переехал — обещание «вот где это лежит» стало ложным.",
        missing_paths.join(", ")
    );

    // 2. Имена в бэктиках: похоже на функцию (`restore_one`, `trash_unavailable`) —
    //    обязано найтись. Поля (`state.recovery`) и слова с точкой не считаются.
    //
    // §3 «Отвергнуто» и §1б «будет отдельный архиватор» называют то, чего нет **нарочно**
    // (`uniform_list`, `viewer_panel`) — это не обещание. Поэтому строка со словами отказа
    // пропускается целиком: проверять «нет» на правду нельзя, у него своя правда.
    let dependencies = ["serde_json", "crc32fast", "md-5", "sha2", "arboard", "trash"];
    let mut missing_fns = Vec::new();
    for line in live.lines() {
        // «Вместо `uniform_list`» и «отвергнуто» называют отсутствующее нарочно.
        if [
            "отвергнут",
            "не делаем",
            "брак",
            "пропускаем",
            "не срочно",
            "вместо",
            "был отвергнут",
        ]
            .iter()
            .any(|word| line.contains(word))
        {
            continue;
        }
        for piece in line.split('`').skip(1).step_by(2) {
            let piece = piece.trim();
            let name = piece.rsplit("::").next().unwrap_or(piece);
            let looks_like_fn = name.len() > 6
                && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && name.contains('_');
            if !looks_like_fn || dependencies.contains(&name) {
                continue;
            }
            // Поле (`state.recovery`, `files_total`) — не функция: имя пришло с точкой или
            // нашлось как поле структуры. `модуль::имя` доказывается файлом `модуль.rs`.
            let is_field = piece.contains('.') || source.contains(&format!(".{name} "));
            if is_field {
                continue;
            }
            // `модуль::имя` — проверяется ИМЯ, а не только модуль: иначе достаточно
            // назвать несуществующую функцию рядом с существующим модулем
            // (`trashbin::restore_the_one`) — и сторож молчит.
            if let Some((module, _)) = piece.rsplit_once("::") {
                let in_module = root().join(format!("crates/{module}/src")).is_dir()
                    || root().join(format!("crates/tn-shell/src/{module}.rs")).is_file();
                if in_module && source.contains(&format!("fn {name}(")) {
                    continue;
                }
            }
            // Граница слова обязательна: `fn restore_one` входит в `fn restore_one_checked`.
            let defined = source.contains(&format!("fn {name}("))
                || source.contains(&format!("fn {name}<"))
                || source.contains(&format!("fn {name}\n"))
                || source.contains(&format!("fn {name} "));
            if !defined && !source.contains(&format!("{name}(")) {
                missing_fns.push(piece.to_string());
            }
        }
    }
    assert!(
        missing_fns.is_empty(),
        "живой `GAPS.md` называет функции, которых нет: {}\n\
         Имя переименовали — обещание «это работает» указывает в пустоту.",
        missing_fns.join(", ")
    );

    // 3. Строка §2, объявившая пункт сделанным, обязана доказать это в коде:
    //    рядом стоит дверь протокола или имя функции. Обратное тоже ловится —
    //    «сделано» без доказательства и есть та ложь, ради которой правило.
    let mut unproven = Vec::new();
    for line in live.lines() {
        if !line.contains("**сделано") {
            continue;
        }
        // Доказательство — любой фрагмент строки, который нашёлся в исходниках:
        // имя функции, поле, дверь протокола в кавычках или `модуль::имя`, чей файл есть
        // (`tn-platform::terminal` — это `crates/tn-platform/src/terminal.rs`).
        let proves = line.split('`').skip(1).step_by(2).any(|piece| {
            let piece = piece.trim();
            if piece.is_empty() {
                return false;
            }
            if source.contains(piece)
                || source.contains(&format!("{piece}("))
                || source.contains(&format!("\"{piece}\""))
            {
                return true;
            }
            // `крейт::предмет`: проверяется предмет — `tn-platform::terminal` доказывается
            // файлом `crates/tn-platform/src/terminal.rs`, а не тем, что крейт существует.
            match piece.rsplit_once("::") {
                Some((module, item)) => {
                    root()
                        .join(format!("crates/{module}/src/{item}.rs"))
                        .is_file()
                        || root()
                            .join(format!("crates/{module}/src/{item}/mod.rs"))
                            .is_file()
                        || root()
                            .join(format!("crates/tn-shell/src/{module}.rs"))
                            .is_file()
                }
                None => false,
            }
        });
        if !proves {
            unproven.push(line.chars().take(90).collect::<String>());
        }
    }
    assert!(
        unproven.is_empty(),
        "живой `GAPS.md` объявляет сделанным без доказательства в коде: {}\n\
         «Сделано» — обещание; пусть рядом стоит имя, по которому его найдут.",
        unproven.join(" | ")
    );
}

/// **`allow(dead_code)` стоит с причиной, а не «на удачу».**
///
/// Заход 106 назвал правило: мёртвый код либо помечен настоящим `cfg` (его нет в сборке,
/// где он не нужен), либо `allow` с объяснением рядом. Заход 129 нашёл два места, где
/// правило ещё не выполнялось: `stage_directory_for_deletion` в `tn-fs/src/ops.rs` жил под
/// голым `#[allow(dead_code)]`, хотя вызывали его **только тесты** — `cfg(all(linux,
/// feature, test))` говорит то же самое, и компилятор это видит; у `Location`
/// в `tn-fs/src/trashbin.rs` причина не была записана вовсе.
///
/// Правило проверяет второе: если `allow(dead_code)` стоит без платформенного `cfg_attr`
/// (то есть глушит предупреждение на всех платформах) и рядом нет объяснения — это забытая
/// строка. Объяснением считается абзац `///`/`//` прямо над атрибутом: он и есть причина.
#[test]
fn every_dead_code_excuse_is_written_down() {
    let mut bare = Vec::new();
    let crates = root().join("crates");
    let mut files = Vec::new();
    collect_rust_files(&crates, &mut files);
    for path in files {
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let name = path
            .strip_prefix(root())
            .unwrap_or(&path)
            .display()
            .to_string();
        let lines: Vec<&str> = source.lines().collect();
        for (number, line) in lines.iter().enumerate() {
            // Только настоящий атрибут: он начинается с `#`. Упоминание в комментарии —
            // объяснение, а не пометка (иначе сторож находил бы сам себя в документации).
            let trimmed = line.trim_start();
            if !(trimmed.starts_with("#[") || trimmed.starts_with("#!["))
                || !trimmed.contains("allow(dead_code)")
            {
                continue;
            }
            // Платформенный вариант — уже с причиной по построению: атрибут говорит,
            // на какой ОС код мёртв (`not(unix)`, `not(windows)`).
            if line.contains("cfg_attr") {
                continue;
            }
            // Иначе ищем объяснение в трёх строках выше — комментарий, а не пустота.
            let evidence = lines[number.saturating_sub(3)..number]
                .iter()
                .any(|above| {
                    let text = above.trim_start();
                    (text.starts_with("//") || text.starts_with("///"))
                        && text.chars().filter(|c| c.is_alphabetic()).count() > 25
                });
            if !evidence {
                bare.push(format!("{name}:{}", number + 1));
            }
        }
    }
    assert!(
        bare.is_empty(),
        "`allow(dead_code)` без записанной причины: {}\n\
         Мёртвый код либо уходит под настоящий `cfg` (его просто нет в такой сборке), либо\n\
         `allow` объясняет, почему он жив (I26: линт — инвариант, а не привычка).",
        bare.join(", ")
    );
}

/// Все `.rs` под каталогом — рекурсивно, без каталога `.git`.
fn collect_rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

/// **Карточка, у которой есть раздел «Сделано (заход N)», не стоит в очереди молча.**
///
/// Заход 131 нашёл три такие: FM-60 (проверка копии, заход 100), FM-61 (одинаковые файлы,
/// заход 103) и FM-62 (журнал и recovery, заход 97). Работа была сделана, приёмки `[x]`,
/// а статус — `[~]`, и карточки висели в `tasks/` и в roadmap как незакрытые. Сторож
/// `a_closed_card_leaves_the_queue` этого не видел: он смотрит только на `**Статус:** [x]`,
/// а `[~]` — «в работе» — законный статус живой карточки.
///
/// Почему это дорого: очередь — основной ответ на вопрос «что делать дальше», и три
/// пункта в ней были мнимыми: человек берёт карточку в работу и находит готовый код.
///
/// Правило: раздел `## Сделано (заход` — признание, что работа сделана. После него два
/// честных пути: `[x]` и переезд в `archive/`, либо **явная причина**, почему карточка
/// ещё жива (`[~]` и слова «осталось», «открыт», «долг», «не сделано»). Второй путь нужен:
/// FM-61 закрыта по поиску, но её долг — двери удаления — живёт дальше.
#[test]
fn a_card_with_a_done_section_is_not_silently_open() {
    let mut stuck = Vec::new();
    for (id, (name, text)) in open_cards() {
        if !text.contains("## Сделано (заход") {
            continue;
        }
        // Настоящий статус — строка без обратных кавычек: `**Статус:** [x]`. Легенда над ней
        // завёрнута в них (`\`**Статус:** [ ]\` — в очереди…`) и статусом не является.
        let mark = text
            .lines()
            .find(|line| line.starts_with("**Статус:** ["))
            .and_then(|line| line.trim_start_matches("**Статус:** [").chars().next())
            .unwrap_or(' ');
        if mark == 'x' {
            // Место такой карточки — `archive/`; об этом скажет `a_closed_card_leaves_the_queue`.
            continue;
        }
        // Живая карточка обязана объяснить, что осталось: без этого «сделано» и «в очереди» —
        // две правды об одном (I16).
        let lower = text.to_lowercase();
        let explains = text.contains("**Статус:** [~]")
            && ["осталось", "открыт", "долг", "не сделано", "ждёт"]
                .iter()
                .any(|word| lower.contains(word));
        if !explains {
            stuck.push(format!("{id} ({name}) — статус [{mark}]"));
        }
    }
    assert!(
        stuck.is_empty(),
        "карточки с разделом «Сделано (заход)» числятся в очереди без причины: {}\n\
         Работа сделана — карточка уезжает в `archive/` со `[x]` и строкой захода в журнале.\n\
         Если остался долг, статус `[~]` обязан назвать его словами «осталось»/«долг»/«ждёт».",
        stuck.join(", ")
    );
}
