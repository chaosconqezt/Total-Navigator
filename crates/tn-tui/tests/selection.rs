//! Хвост M3 через протокол: выделение диапазона, размер каталога и маска.
//!
//! Три обещания, которые человек проверяет глазами, а тест — строками:
//! `Shift+↓` тянет выделение от прошлой отметки, `space` показывает вес
//! каталога, а `Num+`/`Num-` спрашивают маску, вместо того чтобы молчать.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn fixture(tag: &str) -> (PathBuf, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("tn-m3-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let left = base.join("left");
    let right = base.join("right");
    std::fs::create_dir_all(left.join("sub")).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::create_dir_all(base.join("config")).unwrap();
    // У каталога `sub` известный вес: 3 + 4 = 7 байт в двух файлах.
    std::fs::write(left.join("sub/one.bin"), b"abc").unwrap();
    std::fs::write(left.join("sub/two.bin"), b"defg").unwrap();
    for name in ["a.txt", "b.txt", "c.md"] {
        std::fs::write(left.join(name), "x").unwrap();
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

/// Строки панели из ответа `screen`: имя и признак отметки.
fn marked_names(screen: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in screen.lines() {
        // Формат строки: `>   2*  a.txt` — курсор, номер, звёздочка отметки.
        let trimmed = line.trim_start_matches(['>', ' ']);
        let mut chars = trimmed.chars();
        let body: String = chars.by_ref().collect();
        if !body.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
        let rest = &body[digits.len()..];
        let marked = rest.starts_with('*');
        let name = rest
            .trim_start_matches(['*', 'h', ' '])
            .trim()
            .to_string();
        if !name.is_empty() && name != "../" {
            names.push(format!("{}{}", if marked { "*" } else { " " }, name));
        }
    }
    names
}

#[test]
fn shift_down_marks_a_range_from_the_last_mark() {
    let (left, right) = fixture("range");
    let answers = run(
        &[
            "cursor 2",     // sub — первая строка после `..`
            "key insert",   // отметка и шаг вниз
            "key shift-down", // диапазон от отмеченной строки дальше
            "screen",
            "quit",
        ],
        &left,
        &right,
    );
    assert_eq!(answers[1], "ok", "{}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    let rows = marked_names(&answers[3]);
    assert_eq!(
        rows,
        vec!["*sub/", "*a.txt", "*b.txt", " c.md"],
        "диапазон от отмеченной строки до курсора: {}",
        answers[3]
    );
    assert!(answers[3].contains("marks 3"), "{}", answers[3]);
}

#[test]
fn shift_up_extends_the_range_upwards_from_the_mark() {
    let (left, right) = fixture("range-up");
    let answers = run(
        &[
            "cursor 5", // c.md — последняя строка
            "key insert",
            "key shift-up",
            "screen",
            "quit",
        ],
        &left,
        &right,
    );
    let rows = marked_names(&answers[3]);
    assert_eq!(
        rows,
        vec![" sub/", " a.txt", "*b.txt", "*c.md"],
        "диапазон тянется вверх от отметки, а не от курсора: {}",
        answers[3]
    );
    assert!(answers[3].contains("marks 2"), "{}", answers[3]);
}

#[test]
fn space_marks_the_row_and_counts_the_size_of_the_directory() {
    let (left, right) = fixture("size");
    let answers = run(
        &[
            "cursor 2",   // sub
            "key space",  // одна клавиша: отметка ставится, размер каталога считается
            "wait",
            "screen --sizes",
            "quit",
        ],
        &left,
        &right,
    );
    assert_eq!(answers[1], "queued: 1", "счёт идёт в очереди: {}", answers[1]);
    assert_eq!(answers[2], "ok", "{}", answers[2]);
    // Строка отмечена — Пробел не только считает.
    assert!(answers[3].contains("marks 1"), "отметка поставлена: {}", answers[3]);
    // Колонка размера у каталога: 7 байт в двух файлах, а не `<dir>`.
    let sub = answers[3]
        .lines()
        .find(|line| line.contains("sub/"))
        .expect("строка каталога");
    assert!(sub.contains(" 7 "), "вес каталога посчитан: {sub}");
    assert!(!sub.contains("<dir>"), "{sub}");
    // Файлы при этом не тронуты: счёт — это чтение.
    assert!(left.join("sub/one.bin").exists());
}

#[test]
fn space_on_the_parent_row_neither_marks_nor_counts() {
    let (left, right) = fixture("size-parent");
    let answers = run(&["cursor 1", "key space", "state", "quit"], &left, &right);
    assert_eq!(answers[1], "ok", "`..` не повод для ошибки: {}", answers[1]);
    assert!(
        answers[2].contains("\"jobs\":{\"open\":0"),
        "задачи не появилось: {}",
        answers[2]
    );
}

#[test]
fn space_on_a_file_answers_at_once_without_a_job() {
    let (left, right) = fixture("size-file");
    let answers = run(
        &["cursor 3", "key space", "state", "quit"], // a.txt — после sub и ..
        &left,
        &right,
    );
    assert_eq!(answers[1], "ok", "файл уже взвешен: {}", answers[1]);
    assert!(
        answers[2].contains("\"jobs\":{\"open\":0"),
        "лишней задачи не появилось: {}",
        answers[2]
    );
}

#[test]
fn num_plus_asks_for_a_mask_and_marks_by_it() {
    let (left, right) = fixture("mask");
    let answers = run(
        &[
            "key num+",
            "dialog",
            "type *.txt",
            "key enter",
            "screen",
            "quit",
        ],
        &left,
        &right,
    );
    assert!(
        answers[0].starts_with("question:"),
        "маска спрашивается, а не угадывается: {}",
        answers[0]
    );
    assert!(answers[1].contains("kind: mark-mask"), "{}", answers[1]);
    assert_eq!(answers[3], "ok", "диалог принят: {}", answers[3]);
    let rows = marked_names(&answers[4]);
    assert_eq!(
        rows,
        vec![" sub/", "*a.txt", "*b.txt", " c.md"],
        "маска `*.txt` отметила только текстовые: {}",
        answers[4]
    );
}

#[test]
fn num_minus_removes_the_mask_and_says_so_when_nothing_matched() {
    let (left, right) = fixture("unmask");
    let answers = run(
        &[
            "mark *.txt",
            "key num-",
            "type *.txt",
            "key enter",
            "screen",
            "key num-",
            "type zzz*",
            "key enter",
            "quit",
        ],
        &left,
        &right,
    );
    let rows = marked_names(&answers[4]);
    assert_eq!(
        rows,
        vec![" sub/", " a.txt", " b.txt", " c.md"],
        "снятие по маске работает: {}",
        answers[4]
    );
    assert_eq!(
        answers[7], "error: no-match",
        "маска без совпадений не молчит: {}",
        answers[7]
    );
}
