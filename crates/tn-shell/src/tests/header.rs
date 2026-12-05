//! Шапка и футер двух окон текста — один снимок из модели (`F4-19`).
//!
//! Проверки идут дверями `Shell`: заголовок, футер и `state` должны называть одно и то же,
//! а набор полей у просмотра и правки — совпадать.

use super::*;

/// Ключи блока `viewer`/`editor` в `state`: то, что видит агент.
fn state_keys(shell: &Shell, block: &str) -> Vec<String> {
    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state — json");
    state[block]
        .as_object()
        .expect("блок окна — объект")
        .keys()
        .cloned()
        .collect()
}

/// Набор полей у обоих окон один: различие видно только в значениях, а не в форме ответа.
#[test]
fn both_windows_report_the_same_set_of_fields() {
    let dir = work_dir("header-fields");
    let path = dir.join("note.txt");
    std::fs::write(&path, b"one\ntwo\n").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    // Оба окна открыты разом: правка над панелью, просмотр — тоже.
    assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
    assert!(matches!(shell.open_view_path(&path), Outcome::Done));

    let viewer = state_keys(&shell, "viewer");
    let editor = state_keys(&shell, "editor");
    // Просмотр называет ещё своё (ANSI, разметка, дочитывание, статистика, оглавление),
    // правка — своё (проверка разбора, палитра). Общее ядро обязано совпасть целиком.
    for key in [
        "path",
        "builtin",
        "lines",
        "lines_total",
        "bytes",
        "scroll",
        "row",
        "col",
        "dirty",
        "encoding",
        "encoding_auto",
        "line_ending",
        "mixed",
        "mode",
        "markup",
        "raw",
        "binary",
        "truncated",
        "read_only",
        "external_change",
        "zoom",
        "wrap",
        "specials",
        "query",
        "matches",
        "current",
        "hit",
        // Каретка и выделение — одна форма у обоих окон (`F3-13`).
        "cursor",
        "selection",
        "image",
    ] {
        assert!(
            viewer.contains(&key.to_string()),
            "у просмотра нет поля {key}: {viewer:?}"
        );
        assert!(
            editor.contains(&key.to_string()),
            "у правки нет поля {key}: {editor:?}"
        );
    }
    // Поле `selection` есть у обоих окон; пустое значение — `null`, а не пропуск ключа.
    assert!(editor.contains(&"selection".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Заголовок и футер печатаются из снимка: то же имя, те же строки, те же концы строк.
#[test]
fn the_title_and_footer_come_from_one_snapshot() {
    let (mut shell, path) = shell_with_editor("header-title", b"one\ntwo\n");
    let title = shell.editor_title().expect("шапка правки");
    assert!(title.contains(&path.display().to_string()), "{title}");
    assert!(title.contains("3 строк"), "{title}");
    assert!(title.contains("UTF-8"), "{title}");
    assert!(title.contains("LF"), "{title}");

    let screen = shell.render_editor();
    let footer = screen.lines().last().unwrap_or_default();
    assert!(footer.starts_with("-- строка 1 из 3"), "{footer}");
    assert!(footer.contains("UTF-8"), "{footer}");
    assert!(footer.ends_with("F2 записать · Esc закрыть"), "{footer}");

    // Снимок у просмотра того же файла: имя, кодировка и концы строк — те же.
    // Число строк считается по своему источнику (у правки в буфере есть пустая строка
    // после последнего перевода), но поле у обоих одно — `lines`.
    assert!(matches!(shell.open_view_path(&path), Outcome::Done));
    let viewer = shell
        .text_header(tn_core::winmenu::WindowKind::Viewer)
        .expect("снимок");
    let editor = shell
        .text_header(tn_core::winmenu::WindowKind::Editor)
        .expect("снимок");
    assert!(viewer.lines > 0 && editor.lines > 0, "строки названы");
    assert_eq!(viewer.encoding, editor.encoding, "кодировка одна");
    assert_eq!(viewer.line_ending, editor.line_ending, "концы строк одни");
    assert_eq!(viewer.name, editor.name, "имя файла одно");
    // Хвост футера — единственное, чем окна отличаются.
    assert!(
        shell
            .render_viewer()
            .lines()
            .last()
            .unwrap_or_default()
            .ends_with("Esc закрыть")
    );
}

/// Показ невидимых символов — одно состояние модели на оба окна: пробел `·`,
/// табуляция `→`, конец строки `¶`.
#[test]
fn the_specials_flag_shows_invisible_characters_in_both_windows() {
    let dir = work_dir("header-specials");
    let path = dir.join("spaces.txt");
    std::fs::write(&path, b"a b\nc\td\n").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
    assert!(matches!(shell.open_view_path(&path), Outcome::Done));

    assert!(
        !shell.state_json().contains("\"specials\":true"),
        "по умолчанию выключено"
    );
    assert!(matches!(shell.specials_set(true), Outcome::Done));
    assert!(shell.state_json().contains("\"specials\":true"));
    // Правка: пробел стал точкой, табуляция — стрелкой, конец строки — параграфом.
    let editor = shell.render_editor();
    assert!(editor.contains(">      1  a·b¶"), "{editor}");
    assert!(editor.contains("c→d¶"), "{editor}");
    // Просмотр — тем же флагом: состояние одно, окна только рисуют.
    let viewer = shell.render_viewer();
    assert!(viewer.contains("a·b¶"), "{viewer}");
    assert!(viewer.contains("c→d¶"), "{viewer}");

    assert!(matches!(shell.specials_set(false), Outcome::Done));
    let back = shell.render_editor();
    // Выключили — строки снова как в файле (в футере разделители `·` остаются: это подпись).
    assert!(back.contains(">      1  a b\n"), "{back}");
    assert!(!back.contains("a·b"), "{back}");
    assert!(!back.contains("c→d"), "{back}");
    let _ = std::fs::remove_dir_all(&dir);
}
