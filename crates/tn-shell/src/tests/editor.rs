//! Правка `F4` со стороны оболочки — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn editor_key_input_preserves_layout_symbols_spaces_and_uppercase() {
    let (mut shell, _path) = shell_with_editor("typed-symbols", b"");
    let window = tn_core::winmenu::WindowKind::Editor;
    for key in ["A", " ", "+", "-", "*", "/"] {
        assert!(
            matches!(shell.press_in(window, key), Outcome::Done),
            "{key:?}"
        );
    }
    assert_eq!(
        shell.editor().map(|editor| editor.buffer().text()),
        Some("A +-*/".to_string()),
        "раскладочный регистр, пробел и пунктуация доходят до буфера без нормализации"
    );
}

#[test]
fn read_only_refuses_f2_and_line_endings_but_still_reloads() {
    let (mut shell, path) = shell_with_editor("readonly", b"one\ntwo\n");
    assert!(!shell.editor_read_only());
    assert!(matches!(shell.editor_set_read_only(true), Outcome::Done));
    shell.editor_type("X");
    assert_eq!(shell.editor_save(), Outcome::Error("read-only".to_string()));
    assert_eq!(
        shell.editor_toggle_line_ending(),
        Outcome::Error("read-only".to_string())
    );
    assert_eq!(
        std::fs::read(&path).expect("файл цел"),
        b"one\ntwo\n",
        "режим «только чтение» ничего не записал"
    );
    // Перечитывание — не правка: оно разрешено и снимает грязь.
    assert!(matches!(shell.editor_reload_force(), Outcome::Done));
    assert!(
        !shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(true)
    );
}

#[test]
fn changing_encoding_in_an_unnamed_empty_buffer_does_not_read_a_fake_path() {
    let dir = work_dir("encoding-unnamed");
    let mut shell = Shell::new(&dir).expect("оболочка");
    assert!(matches!(shell.editor_new(), Outcome::Done));
    let encoding = tn_fs::TextEncoding::Utf16Le;
    assert!(matches!(
        shell.editor_set_encoding(encoding.label()),
        Outcome::Done
    ));
    assert_eq!(
        shell.editor().map(|editor| editor.encoding()),
        Some(encoding)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn choosing_the_current_line_ending_clears_mixed_state() {
    let (mut shell, _path) = shell_with_editor("clear-mixed-eol", b"one\r\ntwo\n");
    let current = shell.editor().expect("правка").line_ending().label();
    assert!(shell.editor().expect("правка").mixed());
    assert!(matches!(
        shell.editor_set_line_ending(current),
        Outcome::Done
    ));
    assert!(
        !shell.editor().expect("правка").mixed(),
        "смешанный режим снят"
    );
    assert!(shell.editor().expect("правка").is_dirty());
}

#[test]
fn switching_encoding_needs_a_clean_buffer_and_redecodes_the_same_bytes() {
    // «Привет» в Windows-1251: без смены кодировки это не текст, а мусор.
    let (mut shell, _path) = shell_with_editor("encoding", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
    assert!(matches!(
        shell.editor_set_encoding("Windows-1251"),
        Outcome::Done
    ));
    let text = shell
        .editor()
        .map(|editor| editor.buffer().text())
        .unwrap_or_default();
    assert_eq!(text, "Привет");
    assert_eq!(
        shell.editor().map(|editor| editor.encoding().label()),
        Some("Windows-1251")
    );

    // Грязный буфер: текст уже не те байты, перекодировать нечего.
    shell.editor_type("!");
    assert!(matches!(
        shell.editor_set_encoding("UTF-8"),
        Outcome::Error(ref message) if message.starts_with("encoding-locked")
    ));
    assert_eq!(
        shell.editor().map(|editor| editor.encoding().label()),
        Some("Windows-1251"),
        "отказ не меняет кодировку"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_save_refuses_a_file_changed_on_disk_and_overwrite_wins_when_asked() {
    let (mut shell, path) = shell_with_editor("conflict", b"mine\n");
    shell.editor_type("!");
    std::fs::write(&path, b"theirs\n").expect("правка снаружи");
    // Первый `F2` — вопрос, а не молчаливая запись и не код в пустоту.
    assert_eq!(
        shell.editor_save(),
        Outcome::Question("Файл изменён снаружи".to_string())
    );
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"theirs\n",
        "чужое не затёрто"
    );
    // Сознательная перезапись — «Заменить» в этом вопросе (и та же дверь
    // `editor overwrite`, которой пользуется протокол).
    let outcome = shell.dialog_choose(Choice::Overwrite);
    expect_clean_save(&mut shell, outcome);
    assert_eq!(std::fs::read(&path).expect("файл"), b"!mine\n");
    assert!(
        !shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(true)
    );
}

#[test]
fn ignore_external_change_hides_the_banner_once_and_keeps_the_buffer() {
    let (mut shell, path) = shell_with_editor("ignore", b"mine\n");
    shell.editor_type("!");
    std::fs::write(&path, b"theirs\n").expect("правка снаружи");
    assert!(shell.watch_editor_now(), "правка снаружи видна");
    assert!(shell.editor_external_change());
    assert!(matches!(
        shell.editor_ignore_external_change(),
        Outcome::Done
    ));
    assert!(
        !shell.watch_editor_now(),
        "принятую метку не показываем второй раз"
    );
    assert_eq!(
        shell
            .editor()
            .map(|editor| editor.buffer().text())
            .unwrap_or_default(),
        "!mine\n",
        "буфер остался наш"
    );
    // Баннер скрыт, но `F2` всё равно спросит: чужое не затирается молча.
    assert_eq!(
        shell.editor_save(),
        Outcome::Question("Файл изменён снаружи".to_string())
    );
    assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn line_endings_switch_marks_dirty_and_survives_a_save() {
    let (mut shell, path) = shell_with_editor("eol", b"one\ntwo\n");
    assert_eq!(
        shell.editor().map(|editor| editor.line_ending()),
        Some(tn_fs::LineEnding::Lf)
    );
    assert!(matches!(shell.editor_toggle_line_ending(), Outcome::Done));
    assert_eq!(
        shell.editor().map(|editor| editor.line_ending()),
        Some(tn_fs::LineEnding::Crlf)
    );
    assert!(
        shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(false),
        "смена концов строк — изменение файла"
    );
    let outcome = shell.editor_save();
    expect_clean_save(&mut shell, outcome);
    let written = std::fs::read(&path).expect("файл");
    assert_eq!(written, b"one\r\ntwo\r\n");
    // Неизвестное имя — отказ, а не «ближайшее похожее».
    assert!(matches!(
        shell.editor_set_line_ending("CRLF-old"),
        Outcome::Error(ref message) if message.starts_with("unknown-line-ending")
    ));
    // `CR` — известный конец строки с захода 77 (`FM-73`): файл с одиночным `CR` пишется теми же
    // байтами, и выбрать этот стиль руками тоже можно.
    assert_eq!(shell.editor_set_line_ending("CR"), Outcome::Done);
    let outcome = shell.editor_save();
    expect_clean_save(&mut shell, outcome);
    assert_eq!(std::fs::read(&path).expect("файл"), b"one\rtwo\r");
}

// ---- Заход 49: усечённый файл и смешанные концы строк (`F4-16`, `F4-17`) ----

/// Файл больше `EDIT_LIMIT` открывается началом и сразу «только для чтения»: правка
/// ушла бы в начало, а хвост потерялся бы молча (`F4-16`).
#[test]
fn a_truncated_file_opens_read_only_and_says_so() {
    let dir = work_dir("truncated-open");
    let path = dir.join("big.txt");
    let line = "0123456789abcdef\n";
    let mut text = String::new();
    while text.len() as u64 <= crate::EDIT_LIMIT + 4096 {
        text.push_str(line);
    }
    std::fs::write(&path, text.as_bytes()).expect("большой файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert!(matches!(shell.open_edit_path(&path), Outcome::Done));

    let editor = shell.editor().expect("правка открыта");
    assert!(editor.truncated(), "усечение видно в модели");
    assert!(shell.editor_read_only(), "усечённый файл — только чтение");
    // Число строк названо правдой: прочитанное, а всего — `null`, а не догадка.
    assert_eq!(
        editor.lines_total(),
        None,
        "целого числа строк не знает никто"
    );
    assert_eq!(
        shell.editor_type("X"),
        Outcome::Error("read-only".to_string()),
        "правка в усечённый файл запрещена"
    );
    assert!(
        matches!(
            shell.editor_set_read_only(false),
            Outcome::Error(ref code) if code.starts_with("truncated-file")
        ),
        "снять «только чтение» у усечённого файла нельзя"
    );
    // Файл на диске цел: ни одна дверь не записала половину.
    assert_eq!(
        std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
        text.len() as u64
    );
    // В контракте `state` — то же, что видит окно.
    let state = shell.state_json();
    assert!(state.contains("\"truncated\":true"), "{state}");
    assert!(state.contains("\"lines_total\":null"), "{state}");
}

/// Маленький файл — без предупреждений: открывается правимым, концы строк обычные.
#[test]
fn a_small_file_opens_without_warnings() {
    let (shell, _) = shell_with_editor("small-plain", b"one\ntwo\n");
    let editor = shell.editor().expect("правка");
    assert!(!editor.truncated());
    assert!(!shell.editor_read_only());
    assert_eq!(editor.lines_total(), Some(3), "все строки прочитаны");
    assert!(!editor.mixed(), "концы строк одинаковые");
    let state = shell.state_json();
    assert!(state.contains("\"lines_total\":3"), "{state}");
    assert!(state.contains("\"mixed\":false"), "{state}");
}

/// `CRLF` и `LF` в одном файле: подпись «CRLF+LF», `F2` спрашивает, «Отмена» не пишет
/// ничего, «Оставить как было» пишет файл как есть (`F4-17`).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn mixed_line_endings_are_named_and_asked_about_on_save() {
    let contents = b"one\r\ntwo\nthree\r\n";
    let (mut shell, path) = shell_with_editor("mixed-eol", contents);
    let editor = shell.editor().expect("правка");
    assert!(editor.mixed(), "смешанные концы строк видны модели");
    assert_eq!(editor.line_ending_label(), "CRLF+LF");
    assert_eq!(editor.line_ending_id(), "mixed");
    let state = shell.state_json();
    assert!(state.contains("\"mixed\":true"), "{state}");

    shell.editor_type("X");
    // `F2` не пишет молча: сперва вопрос с видимой «Отменой».
    assert!(matches!(shell.editor_save(), Outcome::Question(_)));
    let dialog = shell.dialog().expect("вопрос");
    assert!(matches!(
        dialog.kind,
        tn_core::dialog::DialogKind::Confirm(tn_core::dialog::ConfirmAction::EditorMixedEol)
    ));
    assert_eq!(dialog.choices.len(), 3, "у вопроса есть «Отмена» кнопкой");
    // «Отмена» — ничего не записано.
    assert!(matches!(shell.dialog_cancel(), Outcome::Done));
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        contents,
        "файл не тронут"
    );

    // «Оставить как было» — запись теми же концами строк, что были в файле, по строкам:
    // смесь остаётся смесью, файл не переписан одним стилем молча.
    assert!(matches!(shell.editor_save(), Outcome::Question(_)));
    let outcome = shell.dialog_choose(tn_core::dialog::Choice::KeepAsIs);
    expect_clean_save(&mut shell, outcome);
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"Xone\r\ntwo\nthree\r\n",
        "концы строк каждой строки остались прежними"
    );
    assert!(
        shell.editor().map(|editor| editor.mixed()).unwrap_or(false),
        "файл по-прежнему смешанный — и окно об этом знает"
    );
    // Такой файл снова спросит: ответ «как было» не отменяет вопроса на будущее.
    assert!(matches!(shell.editor_save(), Outcome::Question(_)));

    // «Привести к LF» — файл становится однородным, и вопрос больше не задаётся.
    let outcome = shell.dialog_choose(tn_core::dialog::Choice::ConvertLf);
    expect_clean_save(&mut shell, outcome);
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"Xone\ntwo\nthree\n",
        "все концы строк приведены к LF"
    );
    assert!(!shell.editor().map(|editor| editor.mixed()).unwrap_or(true));
    let outcome = shell.editor_save();
    expect_clean_save(&mut shell, outcome);
}

/// «Сохранить как…» пишет буфер в новый путь, существующий не затирает и переезжает
/// окном на новый файл — иначе первая же `F2` писала бы в старый (`F4-17`).
#[test]
fn save_as_writes_a_new_file_and_never_overwrites() {
    let (mut shell, path) = shell_with_editor("editor-save-as", b"one\ntwo\n");
    let dir = path.parent().expect("каталог").to_path_buf();
    shell.editor_type("X");

    assert_eq!(
        shell.editor_save_as(Path::new("")),
        Outcome::Error("bad-path: empty".to_string())
    );
    let busy = dir.join("busy.txt");
    std::fs::write(&busy, b"keep\n").expect("файл");
    assert!(matches!(
        shell.editor_save_as(&busy),
        Outcome::Error(ref code) if code.starts_with("already-exists")
    ));
    assert_eq!(
        std::fs::read(&busy).expect("файл"),
        b"keep\n",
        "чужой файл цел"
    );

    let target = dir.join("copy.txt");
    assert!(matches!(shell.editor_save_as(&target), Outcome::Done));
    assert_eq!(std::fs::read(&target).expect("новый файл"), b"Xone\ntwo\n");
    assert_eq!(
        std::fs::read(&path).expect("исходный файл"),
        b"one\ntwo\n",
        "исходный файл не тронут"
    );
    // Окно переехало: путь в состоянии и в модели — новый, буфер чист.
    assert_eq!(
        shell.editor().map(|editor| editor.path().to_path_buf()),
        Some(target.clone())
    );
    assert!(shell.state_json().contains("copy.txt"));
    assert!(
        !shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(true)
    );
    // Диалог пути у пункта меню — тот же самый.
    assert!(matches!(shell.open_editor_save_as(), Outcome::Question(_)));
    assert!(matches!(
        shell.dialog().map(|dialog| dialog.kind),
        Some(tn_core::dialog::DialogKind::SaveEditorAs)
    ));
}

/// `F4-11`: выделение снимается, как только каретка идёт без `Shift`, — и остаётся, пока
/// тянут мышью. Одна пара «якорь + каретка» на клавиши и на мышь, без второй копии.
#[test]
fn a_plain_move_drops_the_selection_while_the_mouse_drag_keeps_it() {
    let (mut shell, _path) = shell_with_editor("f4-11", b"alpha beta\ngamma\n");
    assert!(matches!(shell.editor_select_all(), Outcome::Done));
    assert!(shell.editor_selection().is_some(), "Ctrl+A выделил всё");

    // Обычная стрелка — движение без `Shift`: выделение снимается, каретка едет (`F4-11`).
    assert_eq!(
        shell.press_in(tn_core::winmenu::WindowKind::Editor, "right"),
        Outcome::Done
    );
    assert!(
        shell.editor_selection().is_none(),
        "движение без Shift снимает выделение"
    );

    // Мышь: нажатие ставит якорь, протяжка тянет выделение до новой точки.
    assert!(matches!(shell.editor_pointer_down(0, 2), Outcome::Done));
    assert!(
        shell.editor_selection().is_none(),
        "одно нажатие без протяжки — каретка без выделения"
    );
    assert!(matches!(shell.editor_pointer_drag(1, 3), Outcome::Done));
    assert_eq!(
        shell.editor_selection(),
        Some(((0, 2), (1, 3))),
        "протяжка мышью — то же выделение, что у Shift+стрелок"
    );
    assert_eq!(
        shell
            .editor()
            .and_then(|editor| editor.buffer().selected_text())
            .as_deref(),
        Some("pha beta\ngam"),
        "в буфер ляжет ровно подсвеченное"
    );

    // Второе нажатие без протяжки — новый якорь: старое выделение заменено, а не продлено.
    assert!(matches!(shell.editor_pointer_down(1, 0), Outcome::Done));
    assert!(
        shell.editor_selection().is_none(),
        "клик начинает выделение заново"
    );
    // Снимать нечего — дверь так и отвечает, а не молчит `ok` (`select clear`).
    assert_eq!(
        shell.editor_clear_selection(),
        Outcome::Error("nothing-selected".to_string())
    );
}

#[test]
fn switching_to_a_codepage_that_cannot_read_the_bytes_is_refused() {
    // Аудит к `FM-73`: в открытом окне смена кодировки шла через мягкий разбор, и первый же `F2`
    // положил бы на диск `U+FFFD` вместо байта 0xE9.
    let (mut shell, path) = shell_with_editor("encoding-strict", b"caf\xE9 au lait\n");
    // Файл открылся как 1252 — иначе текст не прочитать.
    assert!(matches!(
        shell.editor_set_encoding("windows-1252"),
        Outcome::Done
    ));
    let before = shell
        .editor()
        .map(|editor| editor.buffer().text())
        .unwrap_or_default();
    assert!(before.contains('é'), "{before}");

    let outcome = shell.editor_set_encoding("utf-8");
    let Outcome::Error(text) = outcome else {
        panic!("ожидали отказ, получили {outcome:?}");
    };
    assert!(text.contains("не читаются как"), "{text}");
    // Буфер не подменён огрызками: текст тот же, байты 0xE9 остались в файле.
    let after = shell
        .editor()
        .map(|editor| editor.buffer().text())
        .unwrap_or_default();
    assert_eq!(after, before, "текст не испорчен");
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"caf\xE9 au lait\n",
        "байты на диске не тронуты"
    );
}

#[test]
fn save_as_never_replaces_a_file_that_appeared_while_the_dialog_was_open() {
    // Аудит к `FM-73`: проверка «имени нет» и запись — не одно и то же. Здесь проверяется
    // договор с человеком (файл появился — отказ, файл цел); само окно между проверкой и
    // публикацией закрыто в `tn_fs::write_text_file_new` и доказано в `tn-fs/tests/audit_regressions.rs`.
    let (mut shell, dir_path) = shell_with_editor("save-as-race", b"text\n");
    let dir = dir_path.parent().expect("каталог").to_path_buf();
    let target = dir.join("copy.txt");
    // Файл появился уже после того, как человек набрал имя.
    std::fs::write(&target, b"someone else").expect("чужой файл");
    let outcome = shell.editor_save_as(&target);
    let Outcome::Error(text) = outcome else {
        panic!("ожидали отказ, получили {outcome:?}");
    };
    assert!(text.starts_with("already-exists"), "{text}");
    assert_eq!(std::fs::read(&target).expect("файл"), b"someone else");
}

#[test]
fn a_truncated_buffer_refuses_to_become_a_new_file() {
    // Приёмка `FM-90`, пункт 1, вторая половина: «копия такого буфера запрещена». Усечённый
    // буфер — это начало файла; «Сохранить как…» выдало бы половину за целое, и никто бы этого
    // не заметил: у копии правильное имя, правильные концы строк и правдоподобный размер.
    let dir = work_dir("truncated-save-as");
    let path = dir.join("big.txt");
    let line = "0123456789abcdef\n";
    let mut text = String::new();
    while text.len() as u64 <= crate::EDIT_LIMIT + 4096 {
        text.push_str(line);
    }
    std::fs::write(&path, text.as_bytes()).expect("большой файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert!(matches!(shell.open_edit_path(&path), Outcome::Done));

    let target = dir.join("copy.txt");
    match shell.editor_save_as(&target) {
        Outcome::Error(code) => {
            assert!(code.starts_with("truncated-file:"), "{code}");
        }
        other => panic!("копия усечённого буфера обязана быть отклонена: {other:?}"),
    }
    assert!(
        !target.exists(),
        "файла не появилось: половина не выдана за целое"
    );
    // Дверь называет причину одним кодом, и в `state` она видна: агент не гадает.
    assert!(shell.state_json().contains("\"truncated\":true"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancelling_the_second_question_keeps_the_window_and_the_file() {
    // Приёмка `FM-90`, пункт 4: «Отмена» на втором вопросе оставляет и окно, и файл как были.
    // Заодно проверяется, что намерение снято: иначе следующее `F2` неожиданно закрыло бы окно
    // после отмены операции закрытия.
    let (mut shell, path) = shell_with_editor("cancel-second-question", b"one\n");
    shell.editor_type("X");
    // Чужая правка: запись обязана спросить (`I14б`).
    std::fs::write(&path, b"two two two\n").expect("правка снаружи");
    assert!(
        matches!(shell.editor_close(), Outcome::Question(_)),
        "вопрос о сохранении"
    );
    let second = shell.dialog_choose(Choice::Save);
    assert!(matches!(second, Outcome::Question(_)), "{second:?}");
    assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);

    assert!(shell.editor().is_some(), "окно осталось открытым");
    assert_eq!(
        shell.editor().map(|editor| editor.path().to_path_buf()),
        Some(path.clone()),
        "окно смотрит на прежний файл"
    );
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"two two two\n",
        "чужую правку не затёрли: отмена ничего не пишет"
    );
    assert!(
        shell.editor_intent.is_none(),
        "отмена снимает намерение: следующее сохранение не закроет окно само"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}

#[test]
fn save_as_keeps_the_mixed_line_endings_it_copied() {
    // Аудит к `FM-73`: копия смешанного файла получала один стиль концов строк — байты копии
    // отличались от байтов файла, из которого её сделали, и никто об этом не сказал.
    let (mut shell, path) = shell_with_editor("save-as-mixed", b"a\r\nb\nc\r");
    let dir = path.parent().expect("каталог").to_path_buf();
    let target = dir.join("copy.txt");
    assert!(matches!(shell.editor_save_as(&target), Outcome::Done));
    assert_eq!(
        std::fs::read(&target).expect("копия"),
        b"a\r\nb\nc\r",
        "копия сохраняет ту же карту концов строк"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn closing_an_editor_goes_through_the_second_question() {
    // Аудит к `FM-90`: ответ «Сохранить» при закрытии мог потянуть второй вопрос (файл правили
    // снаружи). После ответа на него запись шла, а закрытие терялось — окно оставалось открытым.
    let (mut shell, path) = shell_with_editor("close-second-question", b"one\n");
    shell.editor_type("X");
    // Чужая правка: другая длина — запись обязана спросить, а не затереть (`I14б`).
    std::fs::write(&path, b"two two two\n").expect("правка снаружи");
    assert!(
        matches!(shell.editor_close(), Outcome::Question(_)),
        "вопрос о сохранении"
    );
    let outcome = shell.dialog_choose(Choice::Save);
    assert!(
        matches!(outcome, Outcome::Question(_)),
        "второй вопрос о чужой правке: {outcome:?}"
    );
    let outcome = shell.dialog_choose(Choice::Overwrite);
    expect_clean_save(&mut shell, outcome);
    assert!(
        shell.editor().is_none(),
        "после ответа на второй вопрос окно закрывается, а не остаётся"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn opening_another_file_goes_through_the_second_question() {
    // Тот же путь для открытия: сохранили — и отложенный файл действительно открылся.
    let (mut shell, path) = shell_with_editor("open-second-question", b"one\n");
    let other = path.parent().expect("каталог").join("second.txt");
    std::fs::write(&other, b"second\n").expect("второй файл");
    shell.editor_type("X");
    std::fs::write(&path, b"two two two\n").expect("правка снаружи");
    assert!(matches!(shell.open_edit_path(&other), Outcome::Question(_)));
    assert!(matches!(
        shell.dialog_choose(Choice::Save),
        Outcome::Question(_)
    ));
    let outcome = shell.dialog_choose(Choice::Overwrite);
    expect_clean_save(&mut shell, outcome);
    assert_eq!(
        shell.editor().map(|editor| editor.path().to_path_buf()),
        Some(other),
        "отложенный файл открыт после ответа"
    );
}

#[test]
fn the_reload_toolbar_button_names_the_key_the_window_really_uses() {
    // Находка `FM-59` п. 5: подсказка брала `shortcut_label(Refresh)` из карты панелей,
    // а там первая привязка `Ctrl+R` — в окне правки эта клавиша переключает
    // «только чтение». Кнопка же жмёт `f5`, то есть перечитывание с диска.
    let (shell, path) = shell_with_editor("tooltip-reload", b"one\n");
    let reload = shell
        .editor_toolbar()
        .into_iter()
        .find(|item| item.id == "reload")
        .expect("в полосе правки есть кнопка перечитывания");
    assert!(
        reload.tooltip.contains("F5"),
        "подсказка перечитывания называет клавишу окна, а не панели: {:?}",
        reload.tooltip
    );
    assert!(
        !reload.tooltip.contains("Ctrl+R"),
        "`Ctrl+R` в окне правки — «только чтение», а не перечитывание: {:?}",
        reload.tooltip
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(&path));
}

#[test]
fn the_encoding_and_line_ending_buttons_name_their_own_keys() {
    // Находка `FM-59`, дыра 11: кнопка кодировки подписывалась клавишей концов строк,
    // а кнопка концов строк — командой панели, которой окно не пользуется: в окне
    // `Ctrl+E` меняет кодировку, `Ctrl+Shift+E` — концы строк, а в карте панелей те же
    // клавиши листают историю ввода и чистят командную строку.
    let (shell, path) = shell_with_editor("tooltip-encoding", b"one\n");

    let encoding = shell
        .text_window_key(Command::ToggleLineEnding, "ctrl-e")
        .expect("подпись смены кодировки");
    assert_eq!(
        encoding, "Ctrl+E",
        "кнопка кодировки называет свою клавишу, а не чужую команду"
    );

    let line_ending = shell
        .text_window_key(Command::ToggleLineEnding, "ctrl-shift-e")
        .expect("подпись концов строк");
    assert_eq!(
        line_ending, "Ctrl+Shift+E",
        "кнопка концов строк называет клавишу окна, а не `CommandLineClear` из карты"
    );

    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(&path));
}

/// **`FM-59`, дыра 2: перенос текста в `F4` работает, а не обещается.**
///
/// Окно правки (`GUI.md` §3) показывает длинную строку сломанной по ширине окна, и
/// у продолжения номера строки нет — это та же строка файла. В модели перенос был
/// мёртвым: `Editor::rows` не читал `text_wrap`. Здесь проверяется само поведение:
/// с переносом одна длинная строка файла даёт несколько строк окна, без переноса — одну.
#[test]
fn a_long_line_is_broken_by_width_only_when_wrap_is_on() {
    let long = "x".repeat(120);
    let (mut shell, path) = shell_with_editor("editor-wrap", format!("{long}\nвторая").as_bytes());

    // Ширина окна — состояние модели: ею и считается перенос (`FM-45`).
    shell.set_text_cols(tn_core::winmenu::WindowKind::Editor, Some(20));

    // Без переноса: одна строка файла — одна строка окна.
    let flat = shell.editor_rows();
    assert_eq!(
        flat.first().map(|row| row.number.trim().to_string()),
        Some("1".to_string()),
        "первая строка окна — первая строка файла"
    );
    assert_eq!(
        flat.len(),
        2,
        "без переноса длинная строка не дробится: строк файла две — и строк окна две"
    );

    // С переносом: та же строка файла даёт несколько строк окна.
    assert!(
        matches!(shell.wrap_toggle(), Outcome::Done),
        "перенос включается"
    );
    let wrapped = shell.editor_rows();
    assert!(
        wrapped.len() > flat.len(),
        "с переносом длинная строка делится по ширине: было {}, стало {}",
        flat.len(),
        wrapped.len()
    );
    // Номер — только у начала строки файла; продолжение остаётся без номера, иначе
    // клик по продолжению и маркер ошибки уезжали бы на выдуманную строку (`FM-59`, дыра 10).
    let numbers: Vec<&str> = wrapped.iter().map(|row| row.number.trim()).collect();
    assert_eq!(numbers[0], "1", "начало длинной строки — номер 1");
    assert!(
        numbers
            .iter()
            .skip(1)
            .take_while(|number| number.is_empty())
            .count()
            > 0,
        "у продолжения переноса номера нет: {numbers:?}"
    );
    // И текст продолжений собирается в исходную строку: перенос режет, а не теряет.
    let glued: String = wrapped
        .iter()
        .take_while(|row| row.number.trim() != "2")
        .map(|row| row.text.clone())
        .collect();
    assert_eq!(
        glued.trim_end(),
        long,
        "перенос режет строку, а не теряет знаки"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог теста"));
}
