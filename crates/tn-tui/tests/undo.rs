//! Отмена через протокол (`docs/HEADLESS.md` §3): агент делает операцию,
//! отменяет её и видит, что каталог вернулся в прежнее состояние.
//!
//! Что здесь сторожится: `Ctrl+Z` возвращает ровно то, что сделала последняя
//! операция, — не больше и не меньше; пустой журнал и невозвратное удаление
//! называются причиной, а не молчанием; журнал не растёт бесконечно.
//!
//! Журнал живёт в памяти сессии, поэтому ответы проверяются по выводу `state` и
//! `screen` внутри одного прогона: смотреть на диск после `quit` бессмысленно —
//! отмена к тому времени уже отработала.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn fixture(tag: &str) -> (PathBuf, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("tn-undo-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let left = base.join("left");
    let right = base.join("right");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::create_dir_all(base.join("config")).unwrap();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(left.join(name), format!("{name} body")).unwrap();
    }
    (left, right)
}

fn run(script: &[&str], left: &Path, right: &Path) -> Vec<String> {
    let config = left.parent().expect("общий каталог").join("config");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
        .arg("--left")
        .arg(left)
        .arg("--right")
        .arg(right)
        .env("TN_CONFIG_DIR", config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("tn-tui запускается");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for line in script {
            writeln!(stdin, "{line}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("tn-tui завершается");
    let text = String::from_utf8(output.stdout).expect("utf-8");
    let mut answers = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if line == "." {
            answers.push(std::mem::take(&mut current).trim_end().to_string());
        } else {
            current.push_str(line);
            current.push('\n');
        }
    }
    assert_eq!(
        answers.len(),
        script.len(),
        "на команду ровно один ответ: {text}"
    );
    answers
}

/// Сколько строк в панели по ответу `state`: `left`/`right` — только цифры
/// состояния, без разбора всего JSON.
fn rows(state: &str, pane: &str) -> usize {
    let key = format!("\"{pane}\":{{");
    let start = state.find(&key).expect("панель в state") + key.len();
    let rest = &state[start..];
    let at = rest.find("\"rows\":").expect("rows в панели") + "\"rows\":".len();
    rest[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("число строк")
}

/// Поле журнала отмены из `state` — вместе с вложенным объектом следующего шага.
fn undo(state: &str) -> String {
    let start = state.find("\"undo\":").expect("журнал в state") + "\"undo\":".len();
    let rest = &state[start..];
    let mut depth = 0usize;
    let mut end = 0usize;
    for (index, ch) in rest.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = index + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    rest[..end].to_string()
}

#[test]
fn copying_and_then_undoing_leaves_the_destination_as_it_was() {
    let (left, right) = fixture("copy");
    let answers = run(
        &[
            "mark *.txt",
            "copy",
            "wait",
            "state",
            "undo",
            "wait",
            "state",
            "quit",
        ],
        &left,
        &right,
    );

    assert_eq!(answers[1], "queued: 1", "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    // Копия состоялась: в правой панели `..` и два файла.
    assert_eq!(rows(&answers[3], "right"), 3, "{}", answers[3]);
    // Журнал отмены виден агенту: что отменится и сколько путей.
    assert_eq!(
        undo(&answers[3]),
        "{\"steps\":1,\"next\":{\"kind\":\"copy\",\"items\":2,\"complete\":true},\"gap\":null}",
        "{}",
        answers[3]
    );

    assert_eq!(answers[4], "queued: 2", "отмена идёт в очередь, как любая работа");
    assert_eq!(answers[5], "ok", "{}", answers[5]);
    assert_eq!(rows(&answers[6], "right"), 1, "созданное убрано: {}", answers[6]);
    assert_eq!(rows(&answers[6], "left"), 3, "источник не тронут: {}", answers[6]);
    assert_eq!(
        undo(&answers[6]),
        "{\"steps\":0,\"next\":null,\"gap\":null}",
        "{}",
        answers[6]
    );
}

#[test]
fn a_trashed_file_comes_back_after_undo() {
    let (left, right) = fixture("trash");
    let answers = run(
        &["mark a.txt", "delete trash", "state", "undo", "wait", "state", "quit"],
        &left,
        &right,
    );
    assert!(answers[1].starts_with("ok"), "{}", answers[1]);
    assert_eq!(rows(&answers[2], "left"), 2, "файл ушёл: {}", answers[2]);
    assert_eq!(answers[3], "queued: 1", "{}", answers[3]);
    assert_eq!(answers[4], "ok", "{}", answers[4]);
    assert_eq!(rows(&answers[5], "left"), 3, "файл вернулся: {}", answers[5]);
    // Содержимое вернулось тем же — это проверяет `tn-fs`, здесь важно, что
    // через протокол видна именно отмена удаления, а не что-то ещё.
    assert_eq!(
        std::fs::read_to_string(left.join("a.txt")).ok().as_deref(),
        Some("a.txt body")
    );
}

#[test]
fn undo_without_anything_to_undo_names_the_reason() {
    let (left, right) = fixture("empty");
    let answers = run(&["undo", "state", "quit"], &left, &right);
    assert_eq!(answers[0], "error: nothing-to-undo", "{}", answers[0]);
    assert_eq!(
        undo(&answers[1]),
        "{\"steps\":0,\"next\":null,\"gap\":null}",
        "{}",
        answers[1]
    );
}

#[test]
fn a_permanent_delete_says_it_cannot_be_undone_instead_of_pretending() {
    let (left, right) = fixture("permanent");
    let answers = run(
        &[
            "mark a.txt",
            "delete permanent",
            "undo",
            "wait",
            "state",
            "quit",
        ],
        &left,
        &right,
    );
    assert!(answers[1].starts_with("ok"), "{}", answers[1]);
    assert!(answers[2].starts_with("queued:"), "{}", answers[2]);
    assert!(
        answers[3].starts_with("error: undo-partial"),
        "отмена называет невозвратное: {}",
        answers[3]
    );
    let journal = undo(&answers[4]);
    assert!(
        journal.contains("a.txt удалён окончательно"),
        "причина названа в состоянии: {journal}"
    );
    assert!(journal.starts_with("{\"steps\":0"), "{journal}");
}

#[test]
fn a_rename_is_undone_by_the_same_step() {
    let (left, right) = fixture("rename");
    let answers = run(
        &[
            "cursor 2", // a.txt: протокол нумерует строки как на экране
            "rename moved.txt",
            "screen",
            "undo",
            "wait",
            "screen",
            "quit",
        ],
        &left,
        &right,
    );
    assert!(answers[1].starts_with("ok"), "{}", answers[1]);
    assert!(answers[2].contains("moved.txt"), "{}", answers[2]);
    assert_eq!(answers[3], "queued: 1", "{}", answers[3]);
    assert_eq!(answers[4], "ok", "{}", answers[4]);
    assert!(answers[5].contains("a.txt"), "имя вернулось: {}", answers[5]);
    assert!(!answers[5].contains("moved.txt"), "новое имя убрано: {}", answers[5]);
}

#[test]
fn the_journal_remembers_only_the_last_ten_operations() {
    let (left, right) = fixture("depth");
    let mut script: Vec<String> = (0..12).map(|index| format!("mkdir d{index}")).collect();
    script.push("state".to_string());
    script.push("quit".to_string());
    let lines: Vec<&str> = script.iter().map(String::as_str).collect();
    let answers = run(&lines, &left, &right);
    let state = &answers[12];
    assert!(
        undo(state).starts_with("{\"steps\":10,"),
        "журнал ограничен десятью шагами: {}",
        undo(state)
    );
    // Ограничение не мешает отменять: последний шаг на месте.
    assert!(
        undo(state).contains("{\"kind\":\"mkdir\""),
        "{}",
        undo(state)
    );
}
