//! Системный буфер и колонки — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn clipboard_without_implementation_refuses_instead_of_staying_silent() {
    // Приёмка карточки: без системного буфера — `no-clipboard`, а не тишина.
    let dir = work_dir("clipboard-null");
    std::fs::write(dir.join("a.txt"), "a").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("a.txt"));
    assert_eq!(
        shell.dispatch(Command::ClipboardNames),
        Outcome::Error("no-clipboard".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clipboard_names_paths_and_unc_copy_selected_rows() {
    let (mut shell, dir) = clipboard_shell("clipboard-names");
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("a.txt"));
    assert!(matches!(
        shell.dispatch(Command::ClipboardNames),
        Outcome::Done
    ));
    assert_eq!(shell.last_clipboard(), Some("a.txt"));

    // Отметки главнее курсора: две строки — две строки текста.
    shell
        .pane_mut(Side::Left)
        .toggle_mark_path(&dir.join("a.txt"));
    shell
        .pane_mut(Side::Left)
        .toggle_mark_path(&dir.join("b.txt"));
    assert!(matches!(
        shell.dispatch(Command::ClipboardNamesPaths),
        Outcome::Done
    ));
    let text = shell.last_clipboard().unwrap_or_default().to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].ends_with("a.txt") && lines[0].starts_with(&dir.display().to_string()));

    // UNC — тот же путь; на Windows с префиксом `\\?\`.
    assert!(matches!(
        shell.dispatch(Command::ClipboardNamesUnc),
        Outcome::Done
    ));
    let unc = shell.last_clipboard().unwrap_or_default().to_string();
    assert!(unc.contains("a.txt"), "{unc}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clipboard_target_path_is_the_second_pane() {
    // Приёмка карточки: «путь получателя» — каталог **второй** панели.
    let (mut shell, dir) = clipboard_shell("clipboard-target");
    assert!(matches!(
        shell.dispatch(Command::ClipboardTargetPath),
        Outcome::Done
    ));
    assert_eq!(
        shell.last_clipboard(),
        Some(dir.join("other").display().to_string().as_str()),
        "получатель — вторая панель, не активная"
    );
    assert!(matches!(
        shell.dispatch(Command::ClipboardSourcePath),
        Outcome::Done
    ));
    assert_eq!(
        shell.last_clipboard(),
        Some(dir.display().to_string().as_str())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn columns_copy_has_name_size_and_date_separated_by_tabs() {
    let (mut shell, dir) = clipboard_shell("columns-copy");
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("a.txt"));
    assert!(matches!(
        shell.dispatch(Command::ColumnsCopy),
        Outcome::Done
    ));
    let text = shell.last_clipboard().unwrap_or_default().to_string();
    assert_eq!(text.split('\t').count(), 3, "три колонки: {text}");
    assert!(text.starts_with("a.txt\t"), "{text}");

    // Полные пути: первая колонка — путь, а не имя.
    assert!(matches!(
        shell.dispatch(Command::ColumnsCopyPaths),
        Outcome::Done
    ));
    let text = shell.last_clipboard().unwrap_or_default().to_string();
    assert!(text.starts_with(&dir.display().to_string()), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn columns_save_ansi_writes_crlf_and_ascii_only() {
    // Приёмка карточки: ANSI-файл — `\r\n` и байтов >127 нет.
    let (mut shell, dir) = clipboard_shell("columns-ansi");
    std::fs::write(dir.join("файл.txt"), "x").expect("файл с не-ASCII именем");
    // Перечитать панель: новый файл появился уже после первого чтения.
    shell.refresh_both();
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("файл.txt"));
    assert!(matches!(
        shell.dispatch(Command::ColumnsSaveAnsi),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    let bytes = std::fs::read(dir.join(COLUMNS_FILE_ANSI)).expect("файл колонок");
    assert!(bytes.iter().all(|byte| *byte <= 127), "только ASCII");
    assert_eq!(bytes.iter().filter(|byte| **byte == b'\r').count(), 1);
    let text = String::from_utf8(bytes).expect("ascii — валидный UTF-8");
    assert!(text.contains("????.txt"), "не-ASCII заменён: {text}");
    assert!(text.ends_with("\r\n"), "перевод строки `\\r\\n`: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paste_from_the_window_asks_naming_destination_and_cancel_writes_nothing() {
    let left = work_dir("paste-ask-left");
    let right = work_dir("paste-ask-right");
    std::fs::write(left.join("a.txt"), b"a").expect("источник");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&left.join("a.txt"));
    assert_eq!(shell.clipboard_set(false), Outcome::Done);
    assert_eq!(shell.dispatch(Command::SwitchPane), Outcome::Done);

    assert!(matches!(
        shell.dispatch(Command::Paste),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().cloned().expect("вопрос о вставке открыт");
    assert!(
        dialog.prompt.contains(&right.display().to_string()),
        "вопрос называет каталог назначения: {}",
        dialog.prompt
    );
    assert!(
        dialog.prompt.contains("a.txt"),
        "вопрос называет источник: {}",
        dialog.prompt
    );
    let _ = shell.dialog_cancel();
    assert!(shell.dialog().is_none(), "вопрос закрыт отменой");
    assert!(!right.join("a.txt").exists(), "отмена — и файл не вставлен");
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn cut_paste_conflict_keeps_only_the_unmoved_remainder_in_the_clipboard() {
    let left = work_dir("cut-paste-partial-left");
    let right = work_dir("cut-paste-partial-right");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(left.join(name), name.as_bytes()).expect("source");
    }
    std::fs::write(right.join("b.txt"), b"existing").expect("conflict target");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    for name in ["a.txt", "b.txt", "c.txt"] {
        shell
            .pane_mut(Side::Left)
            .toggle_mark_path(&left.join(name));
    }
    assert_eq!(shell.clipboard_set(true), Outcome::Done);
    assert_eq!(shell.dispatch(Command::SwitchPane), Outcome::Done);
    // Вставка из окна сначала спрашивает; задача — по «да».
    assert!(matches!(
        shell.dispatch(Command::Paste),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        shell.dialog().map(|dialog| dialog.kind),
        Some(tn_core::dialog::DialogKind::Conflict)
    );
    assert!(
        right.join("a.txt").exists(),
        "успешный префикс уже перенесён"
    );
    assert!(!left.join("a.txt").exists());
    assert_eq!(
        shell.clipboard().map(|clipboard| clipboard.paths.clone()),
        Some(vec![left.join("b.txt"), left.join("c.txt")]),
        "в cut-буфере только конфликтующий файл и остаток"
    );

    // Остаток уже ожидает решения по конфликту; успешный префикс из буфера убран,
    // а конфликтующий файл и ещё не обработанный хвост остаются вырезанными.
    let _ = std::fs::remove_dir_all(left);
    let _ = std::fs::remove_dir_all(right);
}

#[test]
fn replacement_after_cut_is_not_moved_by_paste() {
    let left = work_dir("cut-replaced-left");
    let right = work_dir("cut-replaced-right");
    let source = left.join("a.txt");
    std::fs::write(&source, b"chosen").unwrap();
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&source);
    assert_eq!(shell.clipboard_set(true), Outcome::Done);
    std::fs::rename(&source, left.join("saved")).unwrap();
    std::fs::write(&source, b"replacement").unwrap();
    assert_eq!(shell.dispatch(Command::SwitchPane), Outcome::Done);
    assert!(matches!(
        shell.paste(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Error(_)
    ));
    assert_eq!(std::fs::read(&source).unwrap(), b"replacement");
    assert_eq!(std::fs::read(left.join("saved")).unwrap(), b"chosen");
    assert!(!right.join("a.txt").exists());
    let _ = std::fs::remove_dir_all(left);
    let _ = std::fs::remove_dir_all(right);
}

#[test]
fn finishing_a_paste_does_not_clear_a_clipboard_that_changed_meanwhile() {
    // Приёмка : правило «буфер чистится, только если он всё ещё про эту вставку»
    // проверялось юнит-тестом чистой функции `clipboard_after_paste`. Через очередь проверки не
    // было: вызов на месте мог исчезнуть, а тест остался бы зелёным (найдено при закрытии).
    let left = work_dir("paste-clipboard-left");
    let right = work_dir("paste-clipboard-right");
    std::fs::write(left.join("a.txt"), b"a").expect("файл");
    std::fs::write(left.join("b.txt"), b"b").expect("второй файл");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    // Вырезали a.txt и поставили вставку в правую панель — задача ждёт в очереди.
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&left.join("a.txt"));
    assert_eq!(shell.clipboard_set(true), Outcome::Done);
    shell.pause_jobs();
    assert_eq!(shell.dispatch(Command::SwitchPane), Outcome::Done);
    assert!(
        matches!(shell.dispatch(Command::Paste), Outcome::Question(_)),
        "вставка сначала спрашивает"
    );
    assert!(
        matches!(shell.dialog_accept(), Outcome::Queued(_)),
        "вставка встала в очередь"
    );

    // Пока она ждёт, человек вырезал другое: буфер теперь про b.txt.
    assert_eq!(shell.dispatch(Command::SwitchPane), Outcome::Done);
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&left.join("b.txt"));
    assert_eq!(shell.clipboard_set(true), Outcome::Done);

    assert!(matches!(shell.resume_jobs(), Outcome::Done));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done,
        "вставка a.txt закончилась"
    );
    assert!(right.join("a.txt").exists(), "перенос состоялся");

    let kept = shell.clipboard().expect("новый буфер обязан уцелеть");
    assert_eq!(kept.paths, vec![left.join("b.txt")], "в буфере — b.txt");
    assert!(kept.cut, "вырезание не превратилось в копию");

    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}
