//! Мышь в тексте: один, два и три клика плюс протяжка — тесты оболочки.
//!
//! Карточка захода: современное выделение «как везде» в `F3` и `F4`. Проверяются двери
//! модели (`editor_pointer_click`, `viewer_pointer_click`, `*_pointer_drag`), а не окно:
//! окно только передаёт `click_count`, и красный тест здесь — факт о поведении.

use super::*;

/// Двойной клик в правке выделяет слово, протяжка после него растёт по словам.
#[test]
fn a_double_click_in_the_editor_takes_the_word_and_the_drag_grows_by_words() {
    let (mut shell, _path) =
        shell_with_editor("pointer-editor-word", "alpha beta gamma\n".as_bytes());
    assert_eq!(shell.editor_pointer_click(0, 7, 2), Outcome::Done);
    assert_eq!(
        shell.editor_selection(),
        Some(((0, 6), (0, 10))),
        "слово `beta` под курсором"
    );
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("beta"),
        "в буфер ляжет ровно подсвеченное"
    );

    // Протяжка с зажатой левой кнопкой: разряд взят у нажатия, поэтому тянется слово целиком.
    assert_eq!(shell.editor_pointer_drag(0, 13), Outcome::Done);
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("beta gamma"),
        "протяжка после двойного клика идёт по словам"
    );

    // Один клик рядом — обычная каретка и снятое выделение, а не «слово навсегда».
    assert_eq!(shell.editor_pointer_click(0, 1, 1), Outcome::Done);
    assert!(shell.editor_selection().is_none(), "клик снимает выделение");
    assert_eq!(shell.editor_pointer_drag(0, 4), Outcome::Done);
    assert_eq!(
        shell.editor_selection(),
        Some(((0, 1), (0, 4))),
        "протяжка после одного клика идёт по знакам"
    );
}

/// Тройной клик в правке выделяет логическую строку, протяжка — строки целиком.
#[test]
fn a_triple_click_in_the_editor_takes_the_whole_logical_line() {
    let (mut shell, _path) = shell_with_editor("pointer-editor-line", b"first\nsecond\nthird\n");
    assert_eq!(shell.editor_pointer_click(1, 3, 3), Outcome::Done);
    assert_eq!(shell.editor_selection(), Some(((1, 0), (2, 0))));
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("second\n"),
        "строка с переводом: её вырезают и вставляют целиком"
    );

    assert_eq!(shell.editor_pointer_drag(2, 4), Outcome::Done);
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("second\nthird\n"),
        "вниз — до начала пустой строки после последнего перевода: файл кончается ею"
    );
}

/// Кириллица, пунктуация и клик за концом строки: выделение считается по показанной строке.
#[test]
fn a_double_click_counts_russian_letters_and_punctuation_as_their_own_words() {
    let (mut shell, _path) =
        shell_with_editor("pointer-editor-russian", "привет, мир!\n".as_bytes());
    assert_eq!(shell.editor_pointer_click(0, 2, 2), Outcome::Done);
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("привет"),
        "кириллица — слово"
    );
    assert_eq!(shell.editor_pointer_click(0, 6, 2), Outcome::Done);
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some(","),
        "пунктуация — свой разряд"
    );
    // Клик далеко за концом строки зажимается к последнему знаку и не падает.
    assert_eq!(shell.editor_pointer_click(0, 500, 2), Outcome::Done);
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("!"),
        "за концом строки — последний разряд строки"
    );
    // Пустая строка — не выделение, но и не ошибка: каретка просто встала.
    assert_eq!(shell.editor_pointer_click(1, 0, 2), Outcome::Done);
    assert!(shell.editor_selection().is_none(), "пустая строка");
}

/// В просмотре мышь делает то же самое и сама включает каретку — иначе выделение нечем снять.
#[test]
fn a_click_in_the_viewer_turns_the_caret_on_and_takes_words_and_lines() {
    let dir = work_dir("pointer-viewer");
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta gamma\ndelta\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    assert!(shell.viewer_cursor().is_none(), "до клика каретки нет");

    assert_eq!(shell.viewer_pointer_click(0, 8, 2), Outcome::Done);
    assert!(shell.viewer_cursor().is_some(), "клик включает каретку");
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 6), (0, 10))),
        "слово `beta`"
    );

    // Протяжка: разряд от двойного клика — выделение растёт по словам.
    assert_eq!(shell.viewer_pointer_drag(0, 12), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 6), (0, 16))),
        "beta и gamma целиком"
    );

    // Тройной клик — строка; клик за концом строки не падает.
    assert_eq!(shell.viewer_pointer_click(1, 40, 3), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((1, 0), (1, 5))),
        "последняя строка без выдуманного перевода"
    );
    assert_eq!(shell.viewer_pointer_click(1, 999, 2), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((1, 0), (1, 5))),
        "клик за концом строки зажимается к строке"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dragging_backwards_after_word_or_line_click_keeps_the_clicked_unit_selected() {
    let dir = work_dir("pointer-viewer-reverse");
    let path = dir.join("text.txt");
    std::fs::write(&path, "alpha beta gamma\n").expect("file");
    let mut shell = Shell::new(&dir).expect("shell");
    shell.settle_scans();
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    assert_eq!(shell.viewer_pointer_click(0, 7, 2), Outcome::Done);
    assert_eq!(shell.viewer_pointer_drag(0, 2), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 0), (0, 10))),
        "обратная протяжка включает целиком и прежнее, и новое слово"
    );
    assert_eq!(shell.viewer_pointer_drag(0, 13), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 6), (0, 16))),
        "смена направления всё ещё отсчитывается от слова, с которого начали"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dir = work_dir("pointer-viewer-reverse-line");
    let path = dir.join("text.txt");
    std::fs::write(&path, "first\nsecond\nthird\n").expect("file");
    let mut shell = Shell::new(&dir).expect("shell");
    shell.settle_scans();
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    assert_eq!(shell.viewer_pointer_click(1, 2, 3), Outcome::Done);
    assert_eq!(shell.viewer_pointer_drag(0, 2), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 0), (2, 0))),
        "обратная протяжка включает исходную логическую строку"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Ctrl+C` в обоих окнах копирует то, что выделила мышь: одно выделение на клавиши и мышь.
#[test]
fn ctrl_c_copies_what_the_mouse_selected() {
    // Буфер памяти: в песочнице системного нет, а дверь `Ctrl+C` проверяется целиком.
    let dir_editor = work_dir("pointer-copy");
    let path_editor = dir_editor.join("edit.txt");
    std::fs::write(&path_editor, "alpha beta\n").expect("файл");
    let mut shell = Shell::with_scans(&dir_editor, &dir_editor, ScanPool::default())
        .expect("оболочка")
        .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path_editor), Outcome::Done);
    assert_eq!(shell.editor_pointer_click(0, 7, 2), Outcome::Done);
    assert_eq!(shell.press("ctrl-c"), Outcome::Done);
    assert_eq!(shell.last_clipboard(), Some("beta"));

    let dir = work_dir("pointer-copy-viewer");
    let path = dir.join("text.txt");
    std::fs::write(&path, "раз два три\n").expect("файл");
    let mut viewer = Shell::new(&dir)
        .expect("оболочка")
        .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
    viewer.settle_scans();
    assert_eq!(viewer.open_view_path(&path), Outcome::Done);
    assert_eq!(viewer.viewer_pointer_click(0, 1, 2), Outcome::Done);
    assert_eq!(viewer.press("ctrl-c"), Outcome::Done);
    assert_eq!(
        viewer.last_clipboard(),
        Some("раз"),
        "кириллица копируется целиком"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Разметка (`F3` на `.md`) выделяется мышью так же, как текст: слово берётся из **показанной**
/// строки (маркер `• ` уже раскрыт моделью), тройной клик — вся логическая строка, а `Ctrl+C`
/// кладёт в буфер то, что видно. Раньше разметку рисовал компонент окна, и мышь в ней не работала.
#[test]
fn a_click_in_the_rendered_markdown_takes_the_shown_word() {
    let dir = work_dir("pointer-markdown");
    let path = dir.join("notes.md");
    std::fs::write(&path, "- Never spawn subagents\n- Do not run\n").expect("файл");
    let mut shell = Shell::new(&dir)
        .expect("оболочка")
        .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
    shell.settle_scans();
    assert_eq!(shell.open_view_path(&path), Outcome::Done);

    // Показанная строка — «• Never spawn subagents»: колонки считаются по ней, а не по исходнику.
    let shown = "• Never spawn subagents";
    // Колонка — в **знаках**, а не в байтах: `•` занимает три байта, а выделение считает знаки.
    let spawn = shown
        .chars()
        .position(|ch| ch == 's')
        .expect("слово в показанной строке");
    assert_eq!(shell.viewer_pointer_click(0, spawn + 1, 2), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, spawn), (0, spawn + 5))),
        "двойной клик берёт слово из показанного текста"
    );
    assert_eq!(shell.press("ctrl-c"), Outcome::Done);
    assert_eq!(
        shell.last_clipboard(),
        Some("spawn"),
        "в буфер идёт то, что видно"
    );

    // Тройной клик — строка целиком, вместе с переводом строки у всех, кроме последней.
    assert_eq!(shell.viewer_pointer_click(0, spawn + 1, 3), Outcome::Done);
    assert_eq!(
        shell
            .viewer_selection()
            .map(|selection| (selection.start, selection.end)),
        Some(((0, 0), (1, 0)))
    );

    // «Исходник» (`Ctrl+Shift+M`): та же колонка, но строка — из файла, с маркером списка.
    assert_eq!(shell.press("ctrl-shift-m"), Outcome::Done);
    assert_eq!(shell.viewer_pointer_click(0, 3, 2), Outcome::Done);
    assert_eq!(shell.press("ctrl-c"), Outcome::Done);
    assert_eq!(
        shell.last_clipboard(),
        Some("Never"),
        "в исходнике первое слово — после `- `"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Подсказки пути — дверь модели, а не IO вьюхи (`FM-59`).
///
/// Окно раньше звало `std::fs::read_dir` прямо из своего файла (`AGENTS.md` §5.4):
/// второй источник «что такое каталог» рядом с `tn-fs`. Теперь одна дверь, и её
/// можно проверить без окна: префикс, только каталоги, предел, пустой ввод.
#[test]
fn path_completions_list_directories_by_prefix() {
    let dir = work_dir("completions");
    std::fs::create_dir_all(dir.join("alpha")).expect("alpha");
    std::fs::create_dir_all(dir.join("beta")).expect("beta");
    std::fs::write(dir.join("alpha.txt"), b"x").expect("файл");

    // Префикс `al` оставляет только каталог `alpha`, файл не попадает.
    let found = crate::path_completions(&format!("{}/al", dir.display()), 8);
    assert_eq!(found.len(), 1, "каталог по префиксу: {found:?}");
    assert!(found[0].ends_with("alpha"), "{found:?}");

    // Пустой ввод подсказок не даёт — читать каталог незачем.
    assert!(crate::path_completions("  ", 8).is_empty());

    // Предел соблюдается: два каталога, просим один.
    let one = crate::path_completions(&format!("{}/", dir.display()), 1);
    assert_eq!(one.len(), 1, "предел подсказок: {one:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
