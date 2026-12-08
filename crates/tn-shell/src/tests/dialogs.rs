//! Меню, палитра, клавиши, формы и переименование.

use super::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn a_menu_item_without_a_function_cannot_be_chosen() {
    // В меню есть подписи плана с `✗` (`menu::MenuEntry::Missing`). Выбрать
    // такую нельзя: `menu_items` — единственный список того, что придёт в
    // `Enter`, и в нём обязаны быть ровно выбираемые строки раздела.
    for (index, section) in menu::SECTIONS.iter().enumerate() {
        let lines: Vec<menu::MenuLine> =
            menu::render_view(&KeyMap::default_map(), index, usize::MAX)
                .into_iter()
                .filter(|line| !line.header)
                .collect();
        let selectable = lines
            .iter()
            .filter(|line| line.selectable && !line.title.is_empty())
            .count();
        assert_eq!(
            menu_items(index).len(),
            selectable,
            "раздел «{}»: выбираемых строк и пунктов разное число",
            section.title
        );
        for line in lines.iter().filter(|line| line.missing) {
            assert!(
                !menu_items(index).iter().any(|item| {
                    item.command()
                        .is_some_and(|command| menu::title(command) == line.title.as_str())
                }),
                "пункт с крестиком попал в выбор: {}",
                line.title
            );
        }
    }
}

/// Выделение по имени и по имени+расширению — команды меню «Выделение».
#[test]
fn marking_by_name_from_the_menu_takes_the_right_files() {
    let dir = work_dir("mark-name");
    for name in ["readme.txt", "readme.md", "other.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    std::fs::create_dir_all(dir.join("readme")).expect("каталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("readme.txt"));

    assert_eq!(shell.dispatch(Command::MarkSameName), Outcome::Done);
    let mut names: Vec<String> = shell
        .pane(Side::Left)
        .marked()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    names.sort();
    assert_eq!(names, vec!["readme.md", "readme.txt"], "каталог не в счёте");

    assert_eq!(shell.dispatch(Command::UnmarkSameName), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).marked_count(), 0);

    assert_eq!(shell.dispatch(Command::MarkSameNameExt), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).marked_count(), 1, "только .txt");
    assert_eq!(shell.dispatch(Command::UnmarkSameNameExt), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).marked_count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_regex_replacement_counts_before_it_touches_the_buffer() {
    // Приёмка: «число совпадений, показанное до замены, равно числу замен».
    // Число берётся у той же функции, что отвечает двери `edit regex-count`, и сверяется
    // с тем, что стало в буфере — не по вере в код, а по тексту.
    let dir = work_dir("regex-replace-count");
    let path = dir.join("codes.txt");
    std::fs::write(&path, "123-45\n678-90\nbez nomera\n111-22\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);

    let pattern = r"\d{3}-\d{2}";
    assert_eq!(
        shell.editor_regex_count(pattern),
        Some(3),
        "три номера до замены"
    );
    assert_eq!(
        shell.editor_replace_regex(pattern, "<$0>", false),
        Outcome::Done
    );
    let text = shell
        .editor()
        .map(|editor| editor.buffer().text())
        .expect("правка открыта");
    assert_eq!(
        text.matches('<').count(),
        3,
        "заменено ровно столько, сколько показали"
    );
    assert!(text.contains("<123-45>") && text.contains("<678-90>") && text.contains("<111-22>"));

    // Одна отмена возвращает всю пачку: замена — одна правка, а не три. Отмена идёт
    // тем же путём, что `Ctrl+Z` в окне, — клавишей, а не выдуманной командой.
    assert_eq!(shell.press("ctrl-z"), Outcome::Done);
    assert_eq!(
        shell.editor().map(|editor| editor.buffer().text()),
        Some("123-45\n678-90\nbez nomera\n111-22\n".to_string()),
        "одна отмена вернула всю замену"
    );
    // До `F2` файл не тронут — правка живёт в буфере, как и любая другая (`F4`).
    assert_eq!(
        std::fs::read_to_string(&path).expect("файл"),
        "123-45\n678-90\nbez nomera\n111-22\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_expression_says_so_instead_of_finding_nothing() {
    // Приёмка: «битое выражение — сообщение, ввод не теряется». Дверь отвечает ошибкой,
    // а не `no-match`: иначе человек ищет ошибку в файле, а она в шаблоне.
    let dir = work_dir("regex-broken");
    let path = dir.join("note.txt");
    std::fs::write(&path, "text\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);

    match shell.editor_replace_regex("(незакрытая", "x", false) {
        Outcome::Error(message) => assert!(
            !message.is_empty() && message != "no-match",
            "ошибка про выражение, а не «нет совпадений»: {message}"
        ),
        other => panic!("ожидалась ошибка выражения, а не {other:?}"),
    }
    // Буфер не тронут (файл до `F2` тоже, но проверять надо то, что меняла бы замена).
    assert_eq!(
        shell.editor().map(|editor| editor.buffer().text()),
        Some("text\n".to_string())
    );
    // И «сколько было бы» честно молчит: битое выражение — не ноль совпадений.
    assert_eq!(shell.editor_regex_count("(незакрытая"), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_lookaround_pattern_is_refused_with_words_about_support() {
    // PCRE-привычка: `(?<=…)` — самое частое, что человек приносит из других редакторов.
    // `regex` этого не умеет, и ответ обязан быть про «не поддерживается», а не «нет совпадений».
    let dir = work_dir("regex-lookaround");
    let path = dir.join("money.txt");
    std::fs::write(&path, "100 rub\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    match shell.editor_replace_regex(r"(?<=\d)rub", "RUB", false) {
        Outcome::Error(message) => assert!(
            message.contains("не поддерживается"),
            "сказано, что не поддерживается: {message}"
        ),
        other => panic!("ожидалась ошибка «не поддерживается», а не {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dry_run_counts_and_changes_nothing() {
    // Предпросмотр перед подтверждением: число без правки.
    let dir = work_dir("regex-dry");
    let path = dir.join("a.txt");
    std::fs::write(&path, "a1 b2 c3\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(shell.editor_replace_regex(r"\d", "N", true), Outcome::Done);
    assert_eq!(
        shell.editor().map(|editor| editor.buffer().text()),
        Some("a1 b2 c3\n".to_string()),
        "пробный счёт ничего не поменял"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_replace_window_remembers_which_kind_of_pattern_it_asks_for() {
    // Режим окна замены помнится между вызовами: иначе человек, однажды сменивший
    // подстроку на выражение, каждый раз ищет переключатель заново.
    let dir = work_dir("replace-mode");
    let path = dir.join("x.txt");
    std::fs::write(&path, "a1\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);

    assert_eq!(
        shell.editor_replace_regex_text(),
        "off",
        "по умолчанию — подстрока"
    );
    assert_eq!(shell.editor_replace_regex_mode("on"), Outcome::Done);
    assert_eq!(shell.editor_replace_regex_text(), "on");
    // Окно, открытое теперь, спрашивает выражение: подписи полей это называют.
    assert_eq!(shell.open_replace(), Outcome::Done);
    assert_eq!(
        shell.dialog().map(|dialog| dialog.field_labels()),
        Some(&tn_core::dialog::REPLACE_REGEX_FIELD_LABELS[..]),
        "окно замены называет первое поле «Выражение»"
    );
    assert_eq!(shell.editor_replace_regex_mode("toggle"), Outcome::Done);
    assert_eq!(
        shell.editor_replace_regex_text(),
        "off",
        "toggle возвращает подстроку"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bad_hex_is_refused_and_an_empty_palette_answers_honestly() {
    let dir = work_dir("palette-bad");
    let path = dir.join("style.css");
    std::fs::write(&path, b"a { color: #FF0000; }\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(
        shell.editor_replace_color("#FF0000", "red"),
        Outcome::Error("not-a-hex-color".to_string())
    );
    assert_eq!(
        shell.editor_replace_color("#123456", "#00FF00"),
        Outcome::Error("no-such-color".to_string())
    );
    assert_eq!(
        shell.editor_pick_color(9),
        Outcome::Error("no-such-color".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keyboard_layers_swallow_unhandled_keys_instead_of_reaching_file_commands() {
    let dir = work_dir("modal-layer-keys");
    std::fs::write(dir.join("keep.txt"), b"safe").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();

    assert_eq!(shell.palette_open(), Outcome::Done);
    assert_eq!(shell.press_main("f8"), Outcome::Done);
    assert!(
        shell.palette().is_some(),
        "неизвестная клавиша поглощена палитрой"
    );
    assert!(dir.join("keep.txt").exists(), "F8 не удалил файл под слоем");

    assert_eq!(shell.press_main("escape"), Outcome::Done);
    assert_eq!(shell.menu_open(), Outcome::Done);
    assert_eq!(shell.press_main("f8"), Outcome::Done);
    assert!(shell.menu().is_some(), "неизвестная клавиша поглощена меню");
    assert!(dir.join("keep.txt").exists(), "F8 не удалил файл под меню");

    assert_eq!(shell.menu_close(), Outcome::Done);
    assert_eq!(shell.keys_open(), Outcome::Done);
    assert_eq!(shell.press_main("f8"), Outcome::Done);
    assert!(
        shell.keys_screen().is_some(),
        "неизвестная клавиша поглощена экраном клавиш"
    );
    assert!(
        dir.join("keep.txt").exists(),
        "F8 не удалил файл под экраном клавиш"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modal_pick_blocks_file_commands_including_direct_dispatch() {
    let dir = work_dir("modal-blocks-files");
    let file = dir.join("chosen.txt");
    std::fs::write(&file, b"keep").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&file);
    shell.dialog_open(Dialog::pick("список", vec!["строка".to_string()], None));
    for key in ["delete", "f5", "f6", "f8", "shift-delete", "ctrl-v"] {
        assert_eq!(
            shell.press(key),
            Outcome::Error("dialog-open".to_string()),
            "{key}"
        );
        assert!(
            shell
                .dialog()
                .is_some_and(|dialog| dialog.kind == DialogKind::Pick)
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    }
    for command in [Command::DeletePermanent, Command::Rename, Command::Paste] {
        assert_eq!(
            shell.dispatch(command),
            Outcome::Error("dialog-open".to_string())
        );
        assert!(
            shell
                .dialog()
                .is_some_and(|dialog| dialog.kind == DialogKind::Pick)
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    }
    assert_eq!(
        shell.delete_selection(DeleteMode::Permanent),
        Outcome::Error("dialog-open".to_string())
    );
    assert_eq!(
        shell.rename_cursor("new.txt"),
        Outcome::Error("dialog-open".to_string())
    );
    assert_eq!(
        shell.copy_selection(ConflictPolicy::Ask),
        Outcome::Error("dialog-open".to_string())
    );
    assert_eq!(
        shell.create_file_here("new.txt"),
        Outcome::Error("dialog-open".to_string())
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    assert_eq!(shell.dialog_cancel(), Outcome::Done);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unfocused_tool_dialog_lets_the_pane_have_the_keys() {
    let dir = work_dir("tool-dialog-unfocused");
    std::fs::write(dir.join("a.txt"), b"a").expect("файл");
    std::fs::write(dir.join("b.txt"), b"b").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    // Поиск — инструмент, не вопрос: без фокуса клавиши идут панели, диалог остаётся.
    shell.dialog_open(Dialog::search(&dir.to_string_lossy(), "*", false));
    assert!(
        shell.dialog().is_some_and(|dialog| !dialog.is_modal()),
        "поиск немодален"
    );
    shell.set_dialog_focused(false);
    let before = shell.pane(Side::Left).cursor();
    assert_eq!(shell.press_main("down"), Outcome::Done);
    assert_ne!(
        shell.pane(Side::Left).cursor(),
        before,
        "клавиша ушла панели, а не инструменту"
    );
    assert!(shell.dialog().is_some(), "инструмент остался открыт");
    assert_eq!(
        shell.dispatch(Command::CursorDown),
        Outcome::Done,
        "команды не блокируются расфокусированным инструментом"
    );
    // Фокус инструменту выдаёт его окно (`dialog_focus_slot`): главное окно
    // `set_dialog_focused(true)` ему не ставит — иначе оно крало бы клавиши панели.
    let tool_id = shell.tool_dialogs()[0].0;
    assert_eq!(shell.dialog_focus_slot(tool_id), Outcome::Done);
    assert_eq!(shell.press_main("escape"), Outcome::Done);
    assert!(shell.dialog().is_none(), "в фокусе Escape закрывает инструмент");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_tool_dialogs_coexist_and_focus_picks_the_top() {
    let dir = work_dir("tool-dialogs-stack");
    std::fs::write(dir.join("a.txt"), b"a").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.dialog_open(Dialog::search(&dir.to_string_lossy(), "*", false));
    let search_title = shell.dialog().expect("поиск").title.clone();
    shell.dialog_open(Dialog::name(NameAction::CreateDir, ""));
    assert_eq!(shell.dialog_count(), 2, "второй инструмент не затирает первый");
    let tools = shell.tool_dialogs();
    assert_eq!(tools.len(), 2, "оба — инструменты со своими окнами");
    let search_id = tools[0].0;
    assert_eq!(shell.dialog_focus_slot(search_id), Outcome::Done);
    assert_eq!(
        shell.dialog().expect("верх").title,
        search_title,
        "фокус поднял поиск наверх"
    );
    assert!(shell.dialog_focused());
    assert_eq!(shell.dialog_cancel_slot(search_id), Outcome::Done);
    assert_eq!(shell.dialog_count(), 1, "закрыт только названный слот");
    assert!(shell.dialog().is_some(), "второй инструмент остался");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modal_question_above_a_tool_keeps_its_keys() {
    let dir = work_dir("tool-under-modal");
    std::fs::write(dir.join("a.txt"), b"a").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.dialog_open(Dialog::search(&dir.to_string_lossy(), "*", false));
    let search_title = shell.dialog().expect("поиск").title.clone();
    let search_id = shell.tool_dialogs()[0].0;
    shell.dialog_open(Dialog::confirm(
        ConfirmAction::TrashDelete,
        &["a.txt".to_string()],
    ));
    assert_eq!(shell.dialog_count(), 2);
    assert_ne!(
        shell.dialog_focus_slot(search_id),
        Outcome::Done,
        "инструмент не поднимается над модальным вопросом"
    );
    assert!(
        shell.dialog().is_some_and(Dialog::is_modal),
        "модальный остался верхним"
    );
    assert_eq!(shell.dialog_cancel(), Outcome::Done);
    assert_eq!(
        shell.dialog().map(|dialog| dialog.title.clone()),
        Some(search_title),
        "после ответа инструмент снова верхний"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modal_confirm_takes_keys_even_unfocused() {
    let dir = work_dir("modal-confirm-unfocused");
    std::fs::write(dir.join("a.txt"), b"a").expect("файл");
    std::fs::write(dir.join("b.txt"), b"b").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.dialog_open(Dialog::confirm(
        ConfirmAction::TrashDelete,
        &["a.txt".to_string()],
    ));
    assert!(
        shell.dialog().is_some_and(|dialog| dialog.is_modal()),
        "подтверждение модально"
    );
    shell.set_dialog_focused(false);
    let before = shell.pane(Side::Left).cursor();
    assert_eq!(
        shell.press_main("f8"),
        Outcome::Error("dialog-open".to_string()),
        "неизвестная клавиша поглощена модальным вопросом и без фокуса"
    );
    assert_eq!(
        shell.pane(Side::Left).cursor(),
        before,
        "модальный вопрос не отдал клавишу панели"
    );
    assert_eq!(
        shell.dispatch(Command::CursorDown),
        Outcome::Error("dialog-open".to_string()),
        "команды блокируются модальным вопросом и без фокуса"
    );
    assert_eq!(shell.press_main("escape"), Outcome::Done);
    assert!(shell.dialog().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dialog_does_not_insert_control_shortcuts_as_text() {
    let dir = work_dir("modal-control-text");
    let mut shell = Shell::new(&dir).unwrap();
    shell.dialog_open(Dialog::name(NameAction::CreateFile, "original"));
    let before = shell.dialog().unwrap().text.clone();
    assert_eq!(
        shell.press("ctrl-v"),
        Outcome::Error("dialog-open".to_string())
    );
    assert_eq!(shell.dialog().unwrap().text, before);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn split_dialog_refuses_a_replacement_before_enqueue() {
    let dir = work_dir("split-dialog-replaced");
    let source = dir.join("file.bin");
    std::fs::write(&source, b"chosen").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&source);
    assert!(matches!(shell.ask_split(), Outcome::Question(_)));
    std::fs::rename(&source, dir.join("saved")).unwrap();
    std::fs::write(&source, b"foreign replacement").unwrap();
    assert!(
        matches!(shell.dialog_choose(Choice::Ok), Outcome::Error(ref text) if text.contains("element-changed"))
    );
    assert!(!tn_fs::split::part_path(&source, 1).exists());
    assert_eq!(std::fs::read(&source).unwrap(), b"foreign replacement");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rename_dialog_does_not_rename_a_replacement() {
    let dir = work_dir("rename-replaced");
    let original = dir.join("item.txt");
    let saved = dir.join("saved");
    std::fs::write(&original, b"chosen").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&original);
    assert!(matches!(
        shell.dispatch(Command::Rename),
        Outcome::Question(_)
    ));
    shell.dialog_select_all();
    shell.dialog_type("new.txt");
    std::fs::rename(&original, &saved).unwrap();
    std::fs::write(&original, b"foreign replacement").unwrap();
    let outcome = shell.dialog_accept();
    assert!(
        matches!(outcome, Outcome::Error(ref text) if text.contains("element-changed")),
        "{outcome:?}"
    );
    assert_eq!(std::fs::read(&original).unwrap(), b"foreign replacement");
    assert_eq!(std::fs::read(&saved).unwrap(), b"chosen");
    assert!(!dir.join("new.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn split_dialog_can_delete_the_source_after_a_successful_split() {
    // A14: разрезание по умолчанию исходник не трогает; строка диалога
    // «Исходник после разрезания» просит удалить его после успешного разрезания.
    let dir = work_dir("split-delete-source");
    std::fs::write(dir.join("source.bin"), vec![7u8; 1000]).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "source.bin");
    assert!(matches!(
        shell.dispatch(Command::SplitFile),
        Outcome::Question(_)
    ));
    assert!(
        !shell
            .dialog()
            .expect("диалог разрезания")
            .split_delete_source(),
        "по умолчанию исходник остаётся"
    );
    assert_eq!(shell.dialog_toggle_row_at(0), Outcome::Done);
    assert!(
        shell
            .dialog()
            .expect("диалог разрезания")
            .split_delete_source()
    );
    shell.dialog_select_all();
    shell.dialog_type("300");
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!dir.join("source.bin").exists(), "исходник удалён после разрезания");
    assert!(dir.join("source.bin.001").exists(), "части на месте");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transfer_dialog_verify_row_sets_the_mode_for_this_transfer_only() {
    // Строка «Проверка копии» в диалоге передачи: выбор действует только на эту
    // передачу; сессионный режим (`Ctrl+Alt+V`) не меняется (I.7/A3).
    let dir = work_dir("dialog-verify");
    let right = dir.join("right");
    std::fs::create_dir_all(&right).expect("назначение");
    std::fs::write(dir.join("a.txt"), b"payload").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "a.txt");
    assert!(matches!(shell.ask_transfer(false), Outcome::Question(_)));
    // Диалог открывается с сессионной ступенью (off), строка циклит её локально.
    assert_eq!(
        shell.dialog().expect("диалог передачи").transfer_verify_id(),
        "off"
    );
    assert_eq!(shell.dialog_toggle_row_at(1), Outcome::Done);
    assert_eq!(shell.dialog_toggle_row_at(1), Outcome::Done);
    assert_eq!(
        shell.dialog().expect("диалог передачи").transfer_verify_id(),
        "size-crc32"
    );
    let target = right.to_string_lossy().into_owned();
    shell.dialog_select_all();
    shell.dialog_type(&target);
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    assert_eq!(
        shell.verify_mode(),
        tn_fs::ops::VerifyMode::Off,
        "сессионный режим не тронут выбором в диалоге"
    );
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(std::fs::read(right.join("a.txt")).expect("копия"), b"payload");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mass_rename_stops_when_a_previewed_entry_is_replaced() {
    let dir = work_dir("mass-rename-replaced");
    let original = dir.join("item.txt");
    let saved = dir.join("saved");
    std::fs::write(&original, b"chosen").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.mark_mask("*.txt");
    assert!(matches!(shell.open_mass_rename(), Outcome::Question(_)));
    let fields = [
        "new-".to_string(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    ];
    std::fs::rename(&original, &saved).unwrap();
    std::fs::write(&original, b"foreign replacement").unwrap();
    let input = match &mut shell.dialogs.last_mut().expect("форма").pending {
        PendingAction::MassRename(input) => input.take(),
        _ => None,
    };
    let outcome = shell.apply_mass_rename(&fields, input);
    assert!(
        matches!(outcome, Outcome::Error(ref text) if text.contains("element-changed")),
        "{outcome:?}"
    );
    assert_eq!(std::fs::read(&original).unwrap(), b"foreign replacement");
    assert_eq!(std::fs::read(&saved).unwrap(), b"chosen");
    assert!(!dir.join("new-item.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mass_rename_applies_the_plan() {
    // `Ctrl+M` целиком: форма, превью по модели, применение пар.
    let dir = work_dir("mass-rename");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.press("down");
    shell.press("down");
    assert!(
        matches!(shell.press("ctrl-m"), Outcome::Question(_)),
        "Ctrl+M открывает форму"
    );
    assert_eq!(shell.dialog().map(|dialog| dialog.active_field()), Some(0));
    assert!(matches!(shell.dialog_type("pre-"), Outcome::Done));
    // Превью считается моделью, а не вьюхой: имя и статус видны до `Enter`.
    let prompt = shell
        .dialog()
        .map(|dialog| dialog.prompt.clone())
        .unwrap_or_default();
    assert!(prompt.contains("two.txt → pre-two.txt"), "{prompt}");
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert!(dir.join("pre-two.txt").is_file(), "файл переименован");
    assert!(!dir.join("two.txt").exists(), "старого имени нет");
    assert!(dir.join("pre-two.txt").is_file(), "новое имя на диске");
}

#[test]
fn mass_rename_counts_a_renamed_directory_as_a_directory() {
    let dir = work_dir("mass-rename-dir");
    std::fs::create_dir(dir.join("folder")).expect("каталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.press("down");
    assert!(matches!(shell.press("ctrl-m"), Outcome::Question(_)));
    assert!(matches!(shell.dialog_type("pre-"), Outcome::Done));
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert!(dir.join("pre-folder").is_dir(), "каталог переименован");
    let last = shell.last_op.as_ref().expect("итог операции записан");
    assert_eq!(last.report.dirs, 1, "каталог посчитан каталогом");
    assert_eq!(last.report.files, 0, "файлом не притворяется");
}

#[test]
fn mass_rename_that_fails_midway_keeps_what_it_renamed() {
    // Ошибка на второй паре не отменяет первую: имена, которые успели смениться, названы
    // в отчёте. Раньше `return` стоял выше учёта, и первое переименование исчезало вместе
    // с ошибкой — ни отчёта, ни следа.
    let dir = work_dir("mass-rename-fail");
    for name in ["alpha.txt", "beta.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.mark_mask("*.txt");
    assert!(matches!(shell.press("ctrl-m"), Outcome::Question(_)));
    assert!(matches!(shell.dialog_type("n-"), Outcome::Done));
    // Второй файл исчезает между превью и `Enter`: план построен по именам, а на диске
    // его уже нет — ровно тот случай, когда очередь пар идёт наполовину.
    std::fs::remove_file(dir.join("beta.txt")).expect("убрали второй");
    let outcome = shell.dialog_accept();
    let Outcome::Error(text) = outcome else {
        panic!("ожидали ошибку с отчётом, получили {outcome:?}");
    };
    assert!(text.contains("not-found"), "{text}");
    assert!(dir.join("n-alpha.txt").is_file(), "первая пара выполнена");
    assert!(!dir.join("alpha.txt").exists(), "старого имени нет");
}

#[test]
fn mass_rename_preview_sees_names_the_pane_does_not_show() {
    // «Имя занято?» — вопрос к каталогу, а не к проекции: скрытое и отфильтрованное в
    // `rows` не видно, и превью обещало свободное имя, которое уже занято.
    let dir = work_dir("mass-rename-hidden");
    std::fs::write(dir.join("notes.txt"), b"x").expect("файл");
    std::fs::write(dir.join(".hidden.txt"), b"x").expect("скрытый файл");
    std::fs::write(dir.join("other.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    // Панель показывает `notes.txt`, `other.txt` и не показывает `.hidden-target`.
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(!names.iter().any(|name| name == ".hidden.txt"), "{names:?}");

    cursor_to(&mut shell, "notes.txt");
    assert!(matches!(shell.press("ctrl-m"), Outcome::Question(_)));
    // Поле «найти» — третье, «заменить на» — четвёртое. Правило работает с основой имени,
    // поэтому «notes» превращает `notes.txt` в `.hidden.txt`.
    for _ in 0..2 {
        assert_eq!(shell.dialog_step_field(1), Outcome::Done);
    }
    assert!(matches!(shell.dialog_type("notes"), Outcome::Done));
    assert_eq!(shell.dialog_step_field(1), Outcome::Done);
    assert!(matches!(shell.dialog_type(".hidden"), Outcome::Done));
    let prompt = shell
        .dialog()
        .map(|dialog| dialog.prompt.clone())
        .unwrap_or_default();
    assert!(
        prompt.contains("занято или недопустимо: 1"),
        "скрытое имя считается занятым: {prompt}"
    );
    assert_eq!(
        shell.dialog_accept(),
        Outcome::Error("rename-blocked".to_string()),
        "план с занятым именем не выполняется"
    );
}

#[cfg(unix)]
#[test]
fn mass_rename_blocks_a_target_with_the_same_non_utf8_bytes_before_any_change() {
    use std::os::unix::ffi::OsStrExt;
    let dir = work_dir("mass-rename-raw-collision");
    let first = dir.join("a.txt");
    let second = dir.join(std::ffi::OsStr::from_bytes(b"b\xFF.txt"));
    let occupied = dir.join(std::ffi::OsStr::from_bytes(b"n-b\xFF.txt"));
    for (path, contents) in [
        (&first, b"first".as_slice()),
        (&second, b"second"),
        (&occupied, b"occupied"),
    ] {
        std::fs::write(path, contents).expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert!(shell.pane_mut(Side::Left).toggle_mark_path(&first));
    assert!(shell.pane_mut(Side::Left).toggle_mark_path(&second));
    assert!(matches!(shell.open_mass_rename(), Outcome::Question(_)));
    assert_eq!(shell.dialog_type("n-"), Outcome::Done);
    let prompt = shell.dialog().expect("форма").prompt.clone();
    assert!(prompt.contains("занято или недопустимо: 1"), "{prompt}");
    assert_eq!(
        shell.dialog_accept(),
        Outcome::Error("rename-blocked".to_string())
    );
    assert_eq!(
        std::fs::read(&first).expect("первый не переименован"),
        b"first"
    );
    assert_eq!(
        std::fs::read(&second).expect("второй не переименован"),
        b"second"
    );
    assert_eq!(
        std::fs::read(&occupied).expect("занятая цель цела"),
        b"occupied"
    );
    assert!(!dir.join("n-a.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}
#[test]
fn mass_rename_form_moves_between_fields_with_tab_and_keeps_what_was_typed() {
    // `Tab` идёт по полям правила (а не по кнопкам), и набранное не теряется:
    // иначе «префикс + суффикс» пришлось бы вводить в два захода.
    use tn_core::dialog::Dialog;
    let mut dialog = Dialog::mass_rename(2);
    assert!(dialog.is_form());
    dialog.insert("pre-");
    dialog.step_field(1);
    assert_eq!(dialog.fields()[0], "pre-", "первое поле сохранилось");
    dialog.insert("-done");
    dialog.step_field(-1);
    assert_eq!(dialog.active_field(), 0);
    assert_eq!(dialog.fields()[1], "-done", "второе поле сохранилось");
    assert_eq!(dialog.text, "pre-", "вернулись в первое поле");
    dialog.step_field(-1);
    assert_eq!(
        dialog.active_field(),
        4,
        "с нулевого поля назад — на последнее"
    );
}

#[test]
fn a_renamed_file_is_a_miss_because_the_path_is_in_the_key() {
    let dir = work_dir("viewer-cache-rename");
    let file = dir.join("note.txt");
    std::fs::write(&file, b"same bytes\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    assert_eq!(shell.open_view_path(&file), Outcome::Done);
    assert_eq!(shell.viewer_close(), Outcome::Done);

    let renamed = dir.join("note-2.txt");
    std::fs::rename(&file, &renamed).expect("переименование");
    assert_eq!(shell.open_view_path(&renamed), Outcome::Done);
    let stats = shell.preview_stats();
    assert_eq!((stats.hits, stats.misses, stats.entries), (0, 2, 1));
    assert_eq!(
        shell.viewer().map(|viewer| viewer.path().to_path_buf()),
        Some(renamed),
        "показ идёт с нового пути"
    );
}

#[test]
fn the_menu_highlight_follows_the_item_that_enter_runs() {
    // Скриншот: меню открыто, ни один пункт не подсвечен, а `Enter` выполнял
    // «Просмотр». Проверяем связку целиком: строка с `selected` — это тот
    // пункт, который `menu_run` возьмёт.
    let left = work_dir("menu-left");
    let right = work_dir("menu-right");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let _ = shell.dispatch(Command::MenuOpen);

    for step in 0..4 {
        if step > 0 {
            let _ = shell.menu_move(1);
        }
        let view = shell.menu_view();
        assert!(
            view[0].header,
            "первая строка — заголовок раздела: {view:?}"
        );
        let selected: Vec<&menu::MenuLine> = view.iter().filter(|line| line.selected).collect();
        assert_eq!(selected.len(), 1, "выбран ровно один пункт: {view:?}");
        let command = shell
            .menu_selected_command()
            .expect("пункт под выбором")
            .command()
            .expect("пункт — команда");
        assert!(
            selected[0].text.contains(menu::title(command)),
            "подсвечено {:?}, а Enter выполнит {}",
            selected[0].text,
            command.id()
        );
    }
}

#[test]
fn exit_from_files_menu_produces_a_consumable_quit_request() {
    let dir = work_dir("menu-quit");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.menu_open_section("files"), Outcome::Done);
    let count = shell.menu_view().len();
    for _ in 0..count {
        if shell
            .menu_selected_command()
            .is_some_and(|item| item.command() == Some(Command::Quit))
        {
            break;
        }
        shell.menu_move(1);
    }
    assert!(
        shell
            .menu_selected_command()
            .is_some_and(|item| item.command() == Some(Command::Quit))
    );
    assert_eq!(shell.menu_run(), Outcome::Quit);
    assert!(shell.has_quit());
    assert!(shell.take_quit());
    assert!(!shell.has_quit());
    assert!(!shell.take_quit(), "запрос нельзя выполнить повторно");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rename_dialog_replaces_the_name_instead_of_appending_to_it() {
    // Поле переименования открывается с готовым именем и выделением, поэтому
    // набор заменяет имя. Раньше `insert` дописывал, и `renamed` давало
    // `banana.txtrenamed` — файл с таким именем, а не переименование.
    let dir = work_dir("rename");
    std::fs::write(dir.join("banana.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let _ = shell.set_cursor_row(2);
    let rows = shell.pane(Side::Left).rows();
    assert_eq!(
        rows.get(shell.pane(Side::Left).cursor())
            .map(|entry| entry.display().to_string()),
        Some("banana.txt".to_string())
    );

    match shell.dispatch(Command::Rename) {
        Outcome::Question(title) => assert_eq!(title, "Переименовать"),
        other => panic!("ожидался диалог имени, пришло {other:?}"),
    }
    assert_eq!(
        shell.dialog().map(|dialog| dialog.text.clone()),
        Some("banana.txt".to_string()),
        "имя подставлено"
    );
    assert!(
        shell.dialog().map(Dialog::has_selection).unwrap_or(false),
        "и выделено целиком"
    );

    shell.dialog_type("renamed");
    let _ = shell.dialog_accept();
    shell.settle_scans();

    assert!(dir.join("renamed.txt").exists(), "файл переименован");
    assert!(!dir.join("banana.txt").exists(), "старого имени нет");
    assert!(
        !dir.join("banana.txtrenamed").exists(),
        "и склейки имён тоже нет"
    );
}

#[test]
fn arrows_in_a_dialog_edit_the_field_not_the_pane() {
    // Открытый диалог забирает ввод целиком (I20): `Left`/`Right` в поле имени
    // двигают каретку, а не курсор панели. Раньше они проваливались в биндинги
    // панели — курсор уезжал под диалогом.
    let dir = work_dir("caret");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let _ = shell.set_cursor_row(2);
    let before = shell.pane(Side::Left).cursor();

    let _ = shell.dispatch(Command::Rename);
    let _ = shell.press("left");
    let _ = shell.press("left");
    assert_eq!(
        shell.pane(Side::Left).cursor(),
        before,
        "курсор панели не двинулся"
    );
    // Переименование открылось с выделенной основой и кареткой на её конце (`one|.txt`),
    // два `Left` уводят каретку на две буквы назад.
    assert_eq!(
        shell.dialog().map(Dialog::caret),
        Some(1),
        "каретка в имени"
    );
    shell.dialog_type("X");
    assert_eq!(
        shell.dialog().map(|dialog| dialog.text.clone()),
        Some("oXne.txt".to_string()),
        "буква встала в каретку, а не в конец"
    );
}

#[test]
fn split_and_join_run_from_the_dialog_and_restore_the_bytes() {
    // «Разбить файл…» — диалог размера; «Собрать файлы…» — часть под
    // курсором. Итог проверяется по байтам, а не по числу частей.
    let dir = work_dir("split");
    let payload: Vec<u8> = (0..1000u32).map(|index| (index % 251) as u8).collect();
    std::fs::write(dir.join("source.bin"), &payload).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "source.bin");
    assert!(matches!(
        shell.dispatch(Command::SplitFile),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("диалог размера");
    assert_eq!(
        dialog.kind,
        tn_core::dialog::DialogKind::Split,
        "диалог узнаётся по виду"
    );
    shell.dialog_select_all();
    shell.dialog_type("300");
    // Разбиение и склейка — работы очереди, а не потока окна (аудит 011, A4): ответ диалога
    // принимает задачу, панели перечитываются по её завершении.
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    shell.settle_scans();
    assert_eq!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .filter(|entry| entry.name().to_string_lossy().starts_with("source.bin."))
            .count(),
        4
    );
    // Собираем обратно в другой каталог.
    let back = work_dir("split-back");
    std::fs::remove_file(dir.join("source.bin")).expect("убрать оригинал");
    for part in std::fs::read_dir(&dir).expect("каталог").flatten() {
        let name = part.file_name().to_string_lossy().to_string();
        if name.starts_with("source.bin.") {
            std::fs::rename(part.path(), back.join(&name)).expect("часть");
        }
    }
    let mut shell = Shell::new(&back).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "source.bin.001");
    // Сборка спрашивает перед записью; «да» ставит задачу.
    assert!(matches!(
        shell.dispatch(Command::JoinFiles),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let joined = std::fs::read(back.join("source.bin")).expect("собранный файл");
    assert_eq!(joined, payload, "байты совпали");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&back);
}

#[test]
fn a_split_in_the_queue_answers_with_the_same_report_as_a_copy() {
    // разбиение и склейка отвечают `OpReport`, как копия и удаление, — итог в `last_op`
    // называет готовые части, а не только их число.
    let dir = work_dir("split-report");
    std::fs::write(dir.join("payload.bin"), vec![9u8; 700]).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "payload.bin");
    assert!(matches!(
        shell.dispatch(Command::SplitFile),
        Outcome::Question(_)
    ));
    shell.dialog_select_all();
    shell.dialog_type("300");
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    shell.settle_scans();

    let last = shell.last_op.as_ref().expect("итог операции записан");
    assert_eq!(last.kind, "split");
    assert_eq!(last.report.created.len(), 3, "три части названы по имени");
    assert_eq!(last.report.state(), tn_fs::OpState::Done);
    for part in &last.report.created {
        assert!(part.exists(), "часть на диске: {}", part.display());
    }
    assert!(last.report.parts_left.is_empty(), "остатка нет");

    // Склейка с дырой в нумерации: второй части нет, третья есть — отказ, и он говорит, что не
    // сделано ничего (`.002` убирается: после разбиения он на месте).
    // Исходник разбиения остаётся на месте — убираем, иначе склейке некуда писать.
    std::fs::remove_file(dir.join("payload.bin")).expect("убрать исходник");
    std::fs::remove_file(dir.join("payload.bin.002")).expect("убрать середину");
    shell.settle_scans();
    cursor_to(&mut shell, "payload.bin.001");
    // Сборка спрашивает перед записью; «да» ставит задачу.
    assert!(matches!(
        shell.dispatch(Command::JoinFiles),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let last = shell.last_op.as_ref().expect("итог склейки записан");
    let text = last.report.summary().expect("отказ назван");
    assert!(text.starts_with("missing-part"), "{text}");
    assert_eq!(
        last.report.state(),
        tn_fs::OpState::Failed,
        "не сделано ничего"
    );
    assert!(
        !dir.join("payload.bin").exists(),
        "половины файла не появилось"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_mnemonics_open_the_named_section_not_the_numbered_one() {
    // Мнемоника — про имя раздела: разделы переставлялись, и
    // клавиша не должна открывать «то, что теперь на этом месте».
    let dir = work_dir("mnemonics");
    std::fs::write(dir.join("a.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");

    let expected = [
        (Command::MenuFiles, "files"),
        (Command::MenuMark, "mark"),
        (Command::MenuGo, "go"),
        (Command::MenuShow, "show"),
        (Command::MenuTabs, "tabs"),
        (Command::MenuConfig, "tools"),
        (Command::MenuTools, "tools_menu"),
        (Command::MenuOwn, "own"),
        (Command::MenuHelp, "help"),
    ];
    for (command, id) in expected {
        assert!(
            matches!(shell.dispatch(command), Outcome::Done),
            "{command:?}"
        );
        let state = shell.menu().expect("меню открыто");
        assert_eq!(
            menu::SECTIONS[state.section].id,
            id,
            "{command:?} открыл не тот раздел"
        );
        // Мнемоника открывает меню с первого пункта — как `F9`.
        assert_eq!(state.item, 0, "{command:?}");
        shell.menu_close();
    }

    // Неизвестное имя — ошибка, а не «открыл первое, что нашлось».
    assert!(matches!(
        shell.menu_open_section("nosuch"),
        Outcome::Error(ref code) if code.starts_with("no-section")
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn batch_properties_show_shared_owner_and_mixed_symlink_targets() {
    use std::os::unix::fs::symlink;

    let dir = work_dir("batch-props-links");
    std::fs::write(dir.join("target-a.txt"), b"a").expect("цель A");
    std::fs::write(dir.join("target-b.txt"), b"b").expect("цель B");
    symlink("target-a.txt", dir.join("link-1")).expect("ссылка 1");
    symlink("target-b.txt", dir.join("link-2")).expect("ссылка 2");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let _ = shell.mark_mask("link-*");
    assert_eq!(
        shell.dispatch(Command::Properties),
        Outcome::Question("Свойства: 2 объектов".to_string())
    );

    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state — JSON");
    let rows = state["dialog"]["rows"].as_array().expect("строки свойств");
    let find_val = |id: &str| -> Option<String> {
        rows.iter()
            .find(|r| r["id"] == id)
            .and_then(|r| r["value"].as_str())
            .map(str::to_string)
    };
    assert!(
        find_val("owner").is_some_and(|v| v.starts_with("uid ")),
        "у пачки одного владельца строка owner сохраняется: {rows:?}"
    );
    assert_eq!(
        find_val("target").as_deref(),
        Some("разное"),
        "у двух ссылок на разные цели target = разное: {rows:?}"
    );
    assert_eq!(find_val("marked").as_deref(), Some("да"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `apply_patch_confirmed` намеренно поддержан только на Linux: на Windows нет безопасного
/// применения свойств без гонки, и окно должно ответить `unsupported`, а не делать вид.
#[cfg(target_os = "linux")]
#[test]
fn properties_dialog_supports_row_click_toggle_and_direct_date_typing() {
    let dir = work_dir("props-gui-controls");
    std::fs::write(dir.join("note.txt"), b"hello").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "note.txt");

    assert!(matches!(
        shell.dispatch(Command::Properties),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("карточка свойств открыта");
    assert!(!dialog.dirty(), "до правки кнопка Применить недоступна");

    let check_index = dialog
        .rows()
        .iter()
        .position(tn_core::dialog::CheckRow::is_check)
        .expect("есть строка-галочка");
    let date_index = dialog
        .rows()
        .iter()
        .position(tn_core::dialog::CheckRow::is_date)
        .expect("есть редактируемая строка даты");

    assert_eq!(shell.dialog_toggle_row_at(check_index), Outcome::Done);
    assert!(
        shell.dialog().expect("открыт").dirty(),
        "клик по Checkbox отмечает изменение и включает Применить"
    );
    // Повторный клик возвращает исходное состояние — `dirty` снова снимается.
    assert_eq!(shell.dialog_toggle_row_at(check_index), Outcome::Done);
    assert!(!shell.dialog().expect("открыт").dirty());

    // Клик по полю даты и прямой ввод новой местной даты с клавиатуры.
    assert_eq!(shell.dialog_focus_row(date_index), Outcome::Done);
    assert_eq!(shell.press("ctrl-a"), Outcome::Done);
    for key in [
        "2", "0", "2", "6", "-", "0", "5", "-", "1", "9", "space", "0", "8", ":", "4", "5",
    ] {
        assert_eq!(shell.press(key), Outcome::Done, "клавиша {key}");
    }
    assert_eq!(
        shell.dialog().expect("открыт").rows()[date_index].date_text(),
        Some("2026-05-19 08:45")
    );
    assert!(shell.dialog().expect("открыт").dirty());
    let applied = shell.dialog_choose(tn_core::dialog::Choice::Apply);
    assert!(matches!(applied, Outcome::Question(_)), "{applied:?}");
    assert!(
        !shell.dialog().expect("свойства перечитаны с диска").dirty(),
        "после Применить правка записана, dirty снят"
    );
    let saved_date = shell
        .dialog()
        .and_then(|d| d.rows().iter().find(|r| r.id == "modified"))
        .and_then(tn_core::dialog::CheckRow::date_text)
        .map(str::to_string);
    assert_eq!(saved_date.as_deref(), Some("2026-05-19 08:45"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_question_removes_the_element_it_asked_about() {
    // вопрос несёт снимок, а не имя. Пока человек смотрит на вопрос, по тому же пути
    // мог оказаться другой файл — и удалять его нельзя.
    let dir = work_dir("delete-element");
    let chosen = dir.join("chosen.txt");
    std::fs::write(&chosen, b"ours").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&chosen);
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));

    // Подмена между вопросом и ответом: другой файл под тем же именем.
    std::fs::remove_file(&chosen).expect("убрали свой");
    std::fs::write(&chosen, b"someone else, longer").expect("чужой");

    let queued = shell.dialog_accept();
    assert!(matches!(queued, Outcome::Queued(_)), "{queued:?}");
    let outcome = shell.wait_jobs(std::time::Duration::from_secs(30));
    let Outcome::Error(text) = outcome else {
        panic!("ожидали отказ после сверки снимка, получили {outcome:?}");
    };
    assert!(text.starts_with("element-changed"), "{text}");
    assert_eq!(
        std::fs::read(&chosen).expect("файл цел"),
        b"someone else, longer",
        "чужой файл не тронут"
    );
}

#[test]
fn a_canceled_delete_question_forgets_the_snapshots() {
    // Отказ от вопроса выбрасывает снимки: следующий вопрос снимает свои, а не повторяет прежние.
    let dir = work_dir("delete-cancel");
    let chosen = dir.join("chosen.txt");
    std::fs::write(&chosen, b"first").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&chosen);
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));
    // Пока вопрос открыт, файл подменили; человек нажал `Esc`.
    std::fs::remove_file(&chosen).expect("убрали свой");
    std::fs::write(&chosen, b"second").expect("новый файл");
    assert_eq!(shell.dialog_cancel(), Outcome::Done);
    assert!(chosen.exists(), "отказ ничего не удалил");

    // Новый вопрос — новые снимки: теперь удаляется тот файл, что человек видит.
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&chosen);
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert!(!chosen.exists(), "видимый файл удалён");
}

#[test]
fn join_asks_naming_the_output_and_cancel_writes_nothing() {
    let dir = work_dir("join-ask");
    std::fs::write(dir.join("a.bin.001"), b"part").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    cursor_to(&mut shell, "a.bin.001");

    assert!(matches!(
        shell.dispatch(Command::JoinFiles),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().cloned().expect("вопрос о сборке открыт");
    assert!(dialog.prompt.contains("a.bin"), "{}", dialog.prompt);
    let _ = shell.dialog_cancel();
    assert!(shell.dialog().is_none(), "вопрос закрыт отменой");
    assert!(!dir.join("a.bin").exists(), "отмена — и файл не собран");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn copy_question_names_the_source_path() {
    let dir = work_dir("copy-ask");
    let path = dir.join("a.txt");
    std::fs::write(&path, b"x").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&path);

    assert!(matches!(
        shell.dispatch(Command::Copy),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().cloned().expect("вопрос о копировании открыт");
    assert!(
        dialog.prompt.contains(&path.display().to_string()),
        "вопрос называет полный путь источника: {}",
        dialog.prompt
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
/// `F8` спрашивает **всегда**: до «да» файл на месте,
/// уходит в корзину только по ответу — как у безвозвратного удаления, только обратимого.
#[test]
fn f8_asks_before_sending_the_selection_to_the_trash() {
    let dir = work_dir("trash-f8");
    let path = dir.join("keep.txt");
    std::fs::write(&path, b"keep").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&path);

    assert!(matches!(
        shell.dispatch(Command::Delete),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().cloned().expect("вопрос об удалении открыт");
    assert_eq!(dialog.title, "Удалить");
    assert!(
        dialog.prompt.contains("Отправить в корзину"),
        "{}",
        dialog.prompt
    );
    assert!(
        dialog.choices.contains(&Choice::Cancel),
        "у вопроса об удалении нет «Отмены»: {:?}",
        dialog.choices
    );
    assert!(path.exists(), "до «да» файл на месте");
    let answered = shell.dialog_accept();
    assert!(
        !matches!(answered, Outcome::Error(_)),
        "«да» на вопросе об удалении не должно отказывать: {answered:?}"
    );
    assert!(shell.dialog().is_none(), "вопрос закрыт ответом");
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert!(!path.exists(), "файл уехал в корзину");
    let trash = shell.trash_root.clone().expect("в тестах корзина своя");
    assert_eq!(
        std::fs::read(trash.join("files/keep.txt")).unwrap(),
        b"keep"
    );
    assert!(
        trash.join("info/keep.txt.trashinfo").exists(),
        "запись корзины на месте"
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(trash);
}

#[cfg(unix)]
/// Где корзины нет — вопрос обязателен и говорит именно про безвозвратность.
#[test]
fn f8_asks_before_permanent_delete_when_the_volume_has_no_trash() {
    let dir = work_dir("trash-unavailable-dialog");
    let path = dir.join("keep.txt");
    std::fs::write(&path, b"keep").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    // Корзину некуда создать: каталог только для чтения.
    let blocked = dir.join("blocked");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o500)).unwrap();
    shell.set_trash_root(blocked.join("Trash"));
    shell.pane_mut(Side::Left).set_cursor_to_path(&path);

    let outcome = shell.dispatch(Command::Delete);
    assert!(matches!(outcome, Outcome::Question(_)), "{outcome:?}");
    let dialog = shell.dialog().cloned().expect("вопрос открыт");
    assert_eq!(dialog.title, "Корзины нет");
    assert!(dialog.prompt.contains("безвозвратно"), "{}", dialog.prompt);
    // Отказ ничего не удаляет.
    assert_eq!(shell.dialog_cancel(), Outcome::Done);
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");

    // Согласие — окончательное удаление, и оно названо в итоге.
    assert!(matches!(
        shell.dispatch(Command::Delete),
        Outcome::Question(_)
    ));
    assert!(matches!(
        shell.dialog_choose(Choice::Yes),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert!(!path.exists(), "согласие удалило файл безвозвратно");
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn delete_question_shows_the_names_of_the_selected_items() {
    let dir = work_dir("delete-names");
    for index in 1..=6 {
        std::fs::write(dir.join(format!("file-{index}.txt")), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();

    // Одна строка под курсором — вопрос называет её по имени.
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("file-1.txt"));
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));
    let prompt = shell.dialog().expect("вопрос удаления").prompt.clone();
    assert!(prompt.contains("file-1.txt"), "{prompt}");
    assert!(!prompt.contains("1 шт."), "{prompt}");

    // Пачка: до пяти имён, шестое скрыто за многоточием.
    assert!(matches!(shell.dialog_cancel(), Outcome::Done));
    for index in 1..=6 {
        shell
            .pane_mut(Side::Left)
            .toggle_mark_path(&dir.join(format!("file-{index}.txt")));
    }
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("вопрос окончательного удаления");
    assert!(dialog.prompt.contains("6 шт."), "{}", dialog.prompt);
    for index in 1..=5 {
        assert!(
            dialog.prompt.contains(&format!("file-{index}.txt")),
            "имя {index} потерялось: {}",
            dialog.prompt
        );
    }
    assert!(
        !dialog.prompt.contains("file-6.txt"),
        "шестое имя скрыто: {}",
        dialog.prompt
    );
    assert!(dialog.prompt.ends_with("\n…"), "{}", dialog.prompt);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Shift+F6` при открытом переименовании переключает выделение «основа ↔ всё имя»,
/// а не открывает диалог второй раз. Видно и в модели, и в `state`.
#[test]
fn shift_f6_switches_the_rename_selection_without_reopening_the_dialog() {
    let dir = work_dir("rename-selection");
    std::fs::write(dir.join("banana.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("banana.txt"));

    assert!(matches!(
        shell.dispatch(Command::Rename),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("переименование открыто");
    assert_eq!(dialog.text, "banana.txt");
    assert_eq!(dialog.selection(), Some((0, 6)), "открылось с основой");

    let _ = shell.press("shift-f6");
    assert_eq!(
        shell.dialog().expect("диалог").selection(),
        Some((0, 10)),
        "второй Shift+F6 — всё имя, а не второй диалог"
    );
    assert!(
        shell
            .state_json()
            .to_string()
            .contains("\"selection\":[0,10]"),
        "выделение видно в state: {}",
        shell.state_json()
    );
    let _ = shell.press("shift-f6");
    assert_eq!(
        shell.dialog().expect("диалог").selection(),
        Some((0, 6)),
        "и обратно к основе"
    );
    assert_eq!(
        shell.dialog().expect("диалог").text,
        "banana.txt",
        "клавиша не тронула текст"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_delete_question_leaves_no_confirmation_behind() {
    // `Esc` снимок выбрасывал, а «Нет» — нет. Открытый после этого вопрос об
    // удалении без нового снимка мог сработать по старому выбору.
    let dir = work_dir("delete-refused");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("one.txt"));
    assert!(matches!(
        shell.dispatch(Command::DeletePermanent),
        Outcome::Question(_)
    ));
    // Снимок подтверждения живёт в слоте диалога, а не в staging-поле оболочки:
    // `dialog_open` забирает его при открытии.
    assert!(
        matches!(
            shell.dialogs.last().map(|slot| &slot.pending),
            Some(PendingAction::Delete(Some(targets))) if targets.len() == 1
        ),
        "подтверждение ждёт ответа в слоте диалога"
    );
    assert!(matches!(shell.dialog_choose(Choice::No), Outcome::Done));
    assert!(
        shell.pending_delete.is_none()
            && !shell
                .dialogs
                .iter()
                .any(|slot| matches!(slot.pending, PendingAction::Delete(Some(_)))),
        "отказ означает, что подтверждения больше нет"
    );
    assert!(dir.join("one.txt").exists(), "файл на месте");
}

#[test]
fn transfer_dialog_opens_with_destination_and_confirms_or_cancels() {
    let dir = work_dir("transfer-dialog");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("левый");
    std::fs::create_dir_all(&right).expect("правый");
    std::fs::write(left.join("a.txt"), b"hello").expect("файл");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&left.join("a.txt"));

    // F5 открывает диалог копирования, задачу сразу не ставит.
    assert!(matches!(shell.press("f5"), Outcome::Question(_)));
    assert_eq!(shell.open_jobs(), 0);
    let dialog = shell.dialog().expect("диалог копирования");
    assert_eq!(dialog.kind, DialogKind::Transfer { moving: false });
    assert_eq!(dialog.text, right.to_string_lossy());
    assert_eq!(dialog.transfer_policy_id(), "ask");
    assert!(shell.state_json().contains("\"kind\":\"transfer-copy\""));
    assert!(shell.state_json().contains("\"policy\":\"ask\""));

    // Переключение политики конфликтов.
    assert_eq!(shell.dialog_toggle_row(), Outcome::Done);
    assert_eq!(shell.dialog().expect("диалог").transfer_policy_id(), "skip");

    // Esc отменяет без запуска задачи.
    assert_eq!(shell.press("escape"), Outcome::Done);
    assert!(shell.dialog().is_none());
    assert_eq!(shell.open_jobs(), 0);
    assert!(shell.pending_transfer.is_none());

    // F6 открывает диалог перемещения, Enter подтверждает и ставит задачу.
    assert!(matches!(shell.press("f6"), Outcome::Question(_)));
    assert_eq!(
        shell.dialog().expect("диалог перемещения").kind,
        DialogKind::Transfer { moving: true }
    );
    assert!(shell.state_json().contains("\"kind\":\"transfer-move\""));
    assert!(matches!(shell.press("enter"), Outcome::Queued(_)));
    assert!(shell.dialog().is_none());
    let _ = shell.wait_jobs(std::time::Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&dir);
}

/// **фокус диалогов — `Tab`, `Enter`, `Esc`.**
///
/// Три обещания, которые человек проверяет руками, а тест — здесь:
/// 1. `Tab` не глохнет: в диалоге с полем он уводит на кнопки и ходит по кругу;
/// 2. `Enter` жмёт главную кнопку, а у опасного вопроса главная — «Отмена»;
/// 3. `Esc` закрывает вопрос и не оставляет за собой ни намерения, ни снимков.
#[test]
fn tab_in_a_dialog_with_a_field_moves_to_the_buttons_instead_of_vanshing() {
    let dir = work_dir("dialog-tab-focus");
    std::fs::write(dir.join("banana.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let _ = shell.set_cursor_row(2);
    assert!(matches!(
        shell.dispatch(Command::Rename),
        Outcome::Question(_)
    ));

    // Поле открылось с выделенной основой: сначала набранное заменяет имя.
    let buttons = shell
        .dialog()
        .map(|dialog| dialog.choices.len())
        .unwrap_or(0);
    assert!(buttons >= 2, "у вопроса есть хотя бы «Ок» и «Отмена»");

    // До правки `Tab` здесь молча глох: `press_in_dialog` возвращал `None`,
    // а слой над окнами подставлял `Done` — клавиша исчезала.
    let first = shell.dialog().and_then(|dialog| dialog.selected_choice());
    assert_eq!(
        first.map(|choice| choice.id()),
        Some("ok"),
        "вопрос открывается на главной кнопке"
    );

    // Первый же `Tab` обязан **сдвинуть** выбор: до правки он глох, и `selected`
    // оставался на главной кнопке — тест не дал бы регрессии пройти.
    assert!(matches!(shell.press_main("tab"), Outcome::Done));
    assert_ne!(
        shell
            .dialog()
            .and_then(|dialog| dialog.selected_choice())
            .map(|choice| choice.id()),
        Some("ok"),
        "`Tab` увёл с главной кнопки, а не проглочен"
    );

    // Дальше круг замыкается: оставшиеся шаги возвращают на первую кнопку.
    for _ in 1..buttons {
        assert!(
            matches!(shell.press_main("tab"), Outcome::Done),
            "`Tab` в диалоге с полем обработан, а не проглочен"
        );
    }
    assert_eq!(
        shell
            .dialog()
            .and_then(|dialog| dialog.selected_choice())
            .map(|choice| choice.id()),
        Some("ok"),
        "`Tab` прошёл по кругу и вернулся на главную кнопку"
    );

    // `Shift+Tab` — обратный ход.
    assert!(matches!(shell.press_main("shift-tab"), Outcome::Done));
    assert_ne!(
        shell
            .dialog()
            .and_then(|dialog| dialog.selected_choice())
            .map(|choice| choice.id()),
        Some("ok"),
        "`Shift+Tab` уводит с главной кнопки назад"
    );

    // `Enter` жмёт выбранную кнопку, `Esc` — закрывает вопрос и убирает его целиком.
    assert!(
        matches!(shell.press_main("escape"), Outcome::Done),
        "`Esc` закрывает вопрос"
    );
    assert!(shell.dialog().is_none(), "вопрос закрыт");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn enter_takes_the_default_button_and_a_dangerous_question_defaults_to_cancel() {
    // Главная кнопка — та, что отмечена `is_default`; у вопроса «Сохранить?» это «Да»,
    // а у опасного (overwrite/reload/конец строк) — «Отмена», и `Enter` обязан
    // нажать именно её: подтверждение разрушающего действия не должно быть по умолчанию.
    use tn_core::dialog::{Choice, Dialog, DialogKind};

    let save = Dialog::editor_save("a.txt");
    assert_eq!(
        save.selected_choice().map(Choice::id),
        Some("save"),
        "«Сохранить изменения?» открывается на «Сохранить», а не на «Не сохранять»"
    );

    // Опасные вопросы: своя главная кнопка — «Отмена».
    for dangerous in [
        Dialog::editor_reload("a.txt"),
        Dialog::editor_overwrite("a.txt"),
    ] {
        assert!(
            matches!(dangerous.kind, DialogKind::Confirm(_)),
            "вопрос подтверждения"
        );
        assert_eq!(
            dangerous.selected_choice().map(Choice::id),
            Some("cancel"),
            "опасный вопрос открывается на «Отмене»: {:?}",
            dangerous.title
        );
    }
}

/// «Сравнить» в диалоге F5 показывает новые и изменённые файлы,
/// отметка изменённого — согласие на перезапись, `Esc` из списка — назад в F5.
#[test]
fn compare_in_copy_dialog_copies_only_checked() {
    use tn_core::dialog::Choice;
    let dir = work_dir("compare-copy");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(left.join("root/sub")).expect("источник");
    std::fs::create_dir_all(right.join("root")).expect("назначение");
    std::fs::write(left.join("root/keep.txt"), b"same").expect("одинаковый файл");
    std::fs::write(right.join("root/keep.txt"), b"same").expect("одинаковое назначение");
    // Одинаковые по времени: без этого быстрое сравнение увидело бы разницу
    // в миллисекундах двух последовательных записей.
    let same_time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    for path in [left.join("root/keep.txt"), right.join("root/keep.txt")] {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("открыть для времени");
        file.set_times(std::fs::FileTimes::new().set_modified(same_time))
            .expect("одинаковое время");
    }
    std::fs::write(left.join("root/changed.txt"), b"new-content").expect("изменённый");
    std::fs::write(right.join("root/changed.txt"), b"old").expect("старое назначение");
    std::fs::write(left.join("root/new.txt"), b"fresh").expect("новый файл");
    std::fs::write(left.join("root/sub/nested.txt"), b"nested").expect("вложенный файл");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&left.join("root"));

    assert!(matches!(shell.press("f5"), Outcome::Question(_)));
    assert_eq!(shell.dialog_choose(Choice::Compare), Outcome::Done);
    assert!(shell.dialog().is_none(), "идёт задача сравнения, а не диалог");
    let _ = shell.wait_jobs(std::time::Duration::from_secs(10));
    let dialog = shell.dialog().expect("список сравнения");
    assert_eq!(dialog.kind, DialogKind::CompareTransfer);
    assert!(shell.state_json().contains("compare-transfer"));
    assert!(shell.state_json().contains("changed.txt"));
    let lines = dialog.compare_lines();
    assert_eq!(lines.len(), 3, "одинаковый keep.txt строки не даёт: {lines:?}");
    assert!(
        lines.iter().all(|line| line.checked && line.selectable),
        "новые и изменённые отмечены по умолчанию"
    );
    assert!(
        lines[0].text.contains("changed.txt"),
        "первая строка — изменённый файл: {}",
        lines[0].text
    );

    // Снять отметку с изменённого файла: копироваться будут только новые.
    assert_eq!(shell.press("space"), Outcome::Done);
    assert!(!shell.dialog().expect("диалог").compare_lines()[0].checked);
    assert!(matches!(shell.press("enter"), Outcome::Queued(_)));
    let _ = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(std::fs::read(right.join("root/new.txt")).expect("новый"), b"fresh");
    assert_eq!(
        std::fs::read(right.join("root/sub/nested.txt")).expect("вложенный"),
        b"nested"
    );
    assert_eq!(
        std::fs::read(right.join("root/changed.txt")).expect("нетронутый"),
        b"old",
        "снятый с отметки изменённый файл не перезаписан"
    );

    // Второй круг: changed.txt всё ещё расходится; Esc из списка возвращает в F5.
    shell.pane_mut(Side::Left).set_cursor_to_path(&left.join("root"));
    assert!(matches!(shell.press("f5"), Outcome::Question(_)));
    assert_eq!(shell.dialog_choose(Choice::Compare), Outcome::Done);
    let _ = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(
        shell.dialog().expect("список").kind,
        DialogKind::CompareTransfer
    );
    assert_eq!(shell.press("escape"), Outcome::Done);
    let back = shell.dialog().expect("диалог передачи");
    assert_eq!(back.kind, DialogKind::Transfer { moving: false });
    assert!(
        matches!(
            shell.dialogs.last().map(|slot| &slot.pending),
            Some(PendingAction::Transfer(Some(_)))
        ),
        "источники диалога передачи сохранены в намерении слота"
    );
    assert_eq!(shell.press("escape"), Outcome::Done);
    assert!(shell.dialog().is_none());
    assert!(shell.pending_transfer.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

// Тема в меню «Конфигурация»: список отдаёт семейный кит, оболочка его только
// показывает, помечает текущую и запоминает выбор в `theme.conf`.

fn kit_theme_options() -> Vec<(String, String)> {
    vec![
        ("light".to_string(), "Светлая".to_string()),
        ("dark".to_string(), "Тёмная".to_string()),
        ("system".to_string(), "Система".to_string()),
    ]
}

#[test]
fn theme_parent_hidden_until_the_kit_list_arrives() {
    // Протокол без окна список кита не передаёт: пункта «Тема» в меню нет,
    // а не висит мертвая строка.
    let dir = work_dir("theme-hidden");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.menu_open_section("tools"), Outcome::Done);
    assert!(
        shell.menu_view().iter().all(|line| line.title != "Тема"),
        "без списка кита родителя темы быть не должно: {:?}",
        shell.menu_view()
    );
    assert!(shell.menu_submenu_view().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn theme_submenu_opens_marks_current_and_chooses() {
    let dir = work_dir("theme-menu");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.set_theme_options(kit_theme_options());
    assert_eq!(shell.theme_id(), "system");

    assert_eq!(shell.menu_open_section("tools"), Outcome::Done);
    let parent = shell
        .menu_view()
        .into_iter()
        .find(|line| line.title == "Тема")
        .expect("родитель «Тема» в меню «Конфигурация»");
    assert!(parent.selectable);
    assert!(parent.selected, "выбор сразу стоит на «Тема»: родитель — первый пункт");
    assert!(shell.menu_submenu_view().is_empty(), "подменю ещё закрыто");

    // Стрелка вправо раскрывает подменю и ставит выбор на первый вариант.
    assert_eq!(shell.menu_right(), Outcome::Done);
    let sub = shell.menu_submenu_view();
    assert_eq!(sub.len(), 3, "варианты кита: {sub:?}");
    let marked: Vec<&str> = sub
        .iter()
        .filter(|line| line.marked)
        .map(|line| line.title.as_str())
        .collect();
    assert_eq!(marked, ["Система"], "отмечена текущая тема: {sub:?}");
    assert!(sub[0].selected, "выбор на первом варианте: {sub:?}");
    assert_eq!(shell.theme_submenu_parent(), parent.item);

    // Вниз — «Тёмная», Enter выбирает её и закрывает меню.
    shell.menu_move(1);
    assert_eq!(shell.menu_run(), Outcome::Done);
    assert_eq!(shell.theme_id(), "dark");
    assert!(shell.menu().is_none(), "меню закрылось после выбора темы");

    // Esc сначала закрывает подменю (курсор — на родителя), потом меню.
    assert_eq!(shell.menu_open_section("tools"), Outcome::Done);
    shell.menu_right();
    assert_eq!(shell.menu_escape(), Outcome::Done);
    assert!(shell.menu().is_some(), "первый Esc закрыл только подменю");
    assert!(shell.menu_submenu_view().is_empty());
    let view = shell.menu_view();
    let parent = view
        .iter()
        .find(|line| line.title == "Тема")
        .expect("родитель «Тема»");
    assert!(parent.selected, "курсор вернулся на родителя: {view:?}");
    assert_eq!(shell.menu_escape(), Outcome::Done);
    assert!(shell.menu().is_none(), "второй Esc закрыл меню");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn theme_choice_round_trips_through_theme_conf() {
    let dir = work_dir("theme-conf");
    let config = dir.join("config");
    std::fs::create_dir_all(&config).expect("каталог настроек");
    std::fs::write(config.join("theme.conf"), "dark\n").expect("файл темы");
    let keys = config.join("keys.conf");
    let mut shell =
        Shell::new_at_with_keys(&dir, &dir, keys.clone()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.theme_id(), "dark", "выбор прочитан из theme.conf");
    shell.set_theme_options(kit_theme_options());
    assert_eq!(shell.theme_id(), "dark", "сохранённый выбор из списка не сбрасывается");

    assert_eq!(shell.set_theme("light"), Outcome::Done);
    assert_eq!(
        std::fs::read_to_string(config.join("theme.conf")).expect("файл темы"),
        "light\n",
        "выбор записан обратно в theme.conf"
    );
    assert!(
        matches!(shell.set_theme("gone"), Outcome::Error(_)),
        "неизвестный id при заданном списке кита отклоняется"
    );
    assert_eq!(shell.theme_id(), "light");

    // Тема, которую кит больше не отдаёт, при приходе списка откатывается на system.
    std::fs::write(config.join("theme.conf"), "gone\n").expect("файл темы");
    let mut shell =
        Shell::new_at_with_keys(&dir, &dir, keys).expect("оболочка");
    shell.settle_scans();
    shell.set_theme_options(kit_theme_options());
    assert_eq!(shell.theme_id(), "system");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn left_right_arrows_jump_to_list_ends_and_shift_extends_back() {
    // ←/→ в панели — начало/конец списка (как Home/End); Shift+→ тянет диапазон
    // до конца, обратный Shift+↑ до якоря снимает его целиком — обратно, как
    // при выделении, без насильно отмеченной якорной строки.
    let dir = work_dir("arrows-ends");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Строки: 0 — `..`, дальше файлы по имени.
    shell.dispatch(Command::CursorRight);
    assert_eq!(shell.pane(Side::Left).cursor(), 3, "→ — последняя строка списка");
    shell.dispatch(Command::CursorLeft);
    assert_eq!(shell.pane(Side::Left).cursor(), 0, "← — первая строка списка");

    shell.dispatch(Command::CursorDown); // a.txt под курсором — будущий якорь
    assert_eq!(shell.dispatch(Command::MarkLastExtend), Outcome::Done);
    assert_eq!(
        shell.pane(Side::Left).marked_count(),
        3,
        "a, b, c отмечены диапазоном до конца"
    );
    assert_eq!(shell.dispatch(Command::MarkUpExtend), Outcome::Done);
    assert_eq!(shell.dispatch(Command::MarkUpExtend), Outcome::Done);
    assert_eq!(
        shell.pane(Side::Left).marked_count(),
        0,
        "обратный ход до якоря снял диапазон целиком"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
