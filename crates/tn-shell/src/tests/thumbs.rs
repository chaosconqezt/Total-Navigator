//! Эскизы и быстрый просмотр `Ctrl+Q` — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn thumbnails_view_loads_real_miniatures_and_names_refusals() {
    // `Ctrl+Shift+F1`: миниатюры считает поток задач, отказ виден в `state`.
    let (mut shell, dir) = media_shell("thumbs-view");
    assert!(matches!(
        shell.dispatch(Command::ViewThumbnails),
        Outcome::Done
    ));
    assert_eq!(
        shell.pane(Side::Left).view().id(),
        "thumbnails",
        "режим вида панели"
    );
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let labels = shell.thumbs_labels();
    let names: Vec<&str> = labels.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(labels.len(), 2, "две картинки: {labels:?}");
    assert!(names.iter().any(|path| path.ends_with("wide.png")));
    assert!(labels[0].1.starts_with("PNG 40×20"), "{}", labels[0].1);
    let failed = shell.thumbs_failures();
    assert_eq!(failed.len(), 1, "текст — не картинка: {failed:?}");
    assert!(
        failed[0].0.ends_with("note.txt") && failed[0].1 == "unsupported",
        "{failed:?}"
    );
    // Повторное нажатие возвращает подробный вид.
    assert!(matches!(
        shell.dispatch(Command::ViewThumbnails),
        Outcome::Done
    ));
    assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thumbnails_key_toggles_the_active_panel() {
    // Не только команда, но и клавиша: `Ctrl+Shift+F1` обязана дойти до той же
    // команды через карту привязок, иначе окно и протокол расходятся.
    let (mut shell, dir) = media_shell("thumbs-key");
    assert!(matches!(shell.press("ctrl-shift-f1"), Outcome::Done));
    assert_eq!(shell.pane(Side::Left).view().id(), "thumbnails");
    assert!(matches!(shell.press("ctrl-shift-f1"), Outcome::Done));
    assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thumbnails_refresh_re_reads_selected_rows() {
    let (mut shell, dir) = media_shell("thumbs-refresh");
    shell.dispatch(Command::ViewThumbnails);
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(shell.thumbs_labels().len(), 2);
    // «Обновить выбранные эскизы»: кэш отмеченных забыт и заказан заново.
    shell
        .pane_mut(Side::Left)
        .toggle_mark_path(&dir.join("wide.png"));
    assert!(matches!(
        shell.dispatch(Command::ThumbsRefresh),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(shell.thumbs_labels().len(), 2, "миниатюра вернулась в кэш");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quick_view_shows_text_and_follows_the_cursor() {
    let (mut shell, dir) = media_shell("quick-text");
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("note.txt"));
    assert!(matches!(shell.dispatch(Command::QuickView), Outcome::Done));
    assert!(shell.quick_is_on());
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let view = shell.quick_view().expect("содержимое").clone();
    assert_eq!(view.kind, "text");
    assert_eq!(view.lines[0], "первая строка");

    // Курсор сдвинулся — просмотр идёт за ним.
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("wide.png"));
    shell.settle_scans();
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let view = shell.quick_view().expect("содержимое").clone();
    assert_eq!(view.kind, "image", "картинка — карточкой");
    assert!(view.note.starts_with("PNG 40×20"), "{}", view.note);

    // `Ctrl+Q` второй раз — просмотр закрыт и ничего не держит.
    assert!(matches!(shell.dispatch(Command::QuickView), Outcome::Done));
    assert!(!shell.quick_is_on());
    assert!(shell.quick_view().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quick_view_of_a_binary_file_is_hex_not_a_refusal() {
    let dir = work_dir("quick-hex");
    let path = dir.join("data.bin");
    std::fs::write(&path, [0u8, 1, 2, b'A']).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&path);
    shell.quick_set(true);
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let view = shell.quick_view().expect("содержимое").clone();
    assert_eq!(view.kind, "hex");
    assert!(view.lines[0].contains("00 01 02 41"), "{}", view.lines[0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_menu_thins_the_list_and_keeps_the_journal_whole() {
    // `Alt+↓` — список мест, `Alt+Shift+↓` — журнал без прореживания.
    let dir = work_dir("history-menu");
    let inner = dir.join("inner");
    std::fs::create_dir_all(inner.join("deep")).expect("каталоги");
    let sibling = dir.join("sibling");
    std::fs::create_dir_all(&sibling).expect("сосед");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Left, &inner);
    shell.settle_scans();
    shell.navigate(Side::Left, &inner.join("deep"));
    shell.settle_scans();
    // Соседний каталог: предок внутри него не лежит, поэтому в коротком
    // списке он остаётся — иначе список схлопнулся бы до одной строки.
    shell.navigate(Side::Left, &sibling);
    shell.settle_scans();

    let short = shell.history_items(false);
    assert_eq!(short[0], format!("* {}", sibling.display()), "{short:?}");
    assert_eq!(short.len(), 2, "сосед и глубокий каталог: {short:?}");
    // Родитель в коротком списке не нужен: мы уже внутри него.
    assert!(
        !short
            .iter()
            .any(|item| item.ends_with(&format!("{}", inner.display()))),
        "предок выброшен из короткого списка: {short:?}"
    );

    let full = shell.history_items(true);
    assert!(full.len() > short.len(), "журнал целиком длиннее: {full:?}");
    assert!(
        full.iter()
            .any(|item| item.ends_with(&format!("{}", inner.display()))),
        "в журнале предок остался: {full:?}"
    );

    // Цифра в списке — сразу переход на эту строку, как в TC.
    assert!(matches!(
        shell.dispatch(Command::HistoryList),
        Outcome::Question(_)
    ));
    let items = shell.dialog().expect("список").pick_items().to_vec();
    assert!(items.len() >= 2, "{items:?}");
    let target = items[1].clone();
    let target = target
        .strip_prefix("* ")
        .unwrap_or(target.as_str())
        .to_string();
    assert!(matches!(shell.dialog_pick_number("2"), Outcome::Done));
    assert!(shell.dialog().is_none(), "выбор цифрой закрывает список");
    assert_eq!(
        shell.pane(Side::Left).location().display().to_string(),
        target,
        "ушли на строку 2"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_list_is_empty_off_the_record() {
    // Свежая панель: в истории только она сама, меню показывает одну строку.
    let dir = work_dir("history-one");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let items = shell.history_items(false);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(
        items[0].starts_with("* "),
        "текущий каталог помечен: {items:?}"
    );
}

#[test]
fn a_busy_file_is_checked_before_the_operation_starts() {
    // На Unix занятости не видно — проверка молчит и не мешает операции;
    // на Windows она отказывает до первого изменения (`FS-SAFETY.md` §6).
    let dir = work_dir("busy");
    let source = dir.join("note.txt");
    std::fs::write(&source, "x").expect("файл");
    let target = dir.join("dest");
    std::fs::create_dir_all(&target).expect("каталог");
    assert_eq!(tn_fs::busy_note(&source), None);
    assert!(tn_fs::ops::refuse_busy(std::slice::from_ref(&source)).is_ok());
    let report = tn_fs::ops::copy(
        std::slice::from_ref(&source),
        &target,
        tn_fs::ConflictPolicy::Ask,
        &tn_fs::CancelToken::new(),
    )
    .expect("копия");
    assert_eq!(report.files, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alt_f2_moves_the_right_pane_and_leaves_the_left_alone() {
    // `Alt+F1`/`Alt+F2` выбирают диск для своей панели, а не для активной.
    let dir = work_dir("drives-side");
    let left = dir.join("left");
    let right = dir.join("right");
    let other = dir.join("other");
    for path in [&left, &right, &other] {
        std::fs::create_dir_all(path).expect("каталог");
    }
    let mut shell = Shell::new(&left).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Right, &right);
    shell.settle_scans();
    assert_eq!(shell.active(), Side::Left, "активна левая панель");

    let items = vec![other.display().to_string()];
    assert!(matches!(
        shell.open_pick_for(Side::Right, "Выбор диска", items),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Done));
    assert_eq!(
        shell.pane(Side::Right).location(),
        other.as_path(),
        "правая панель ушла на выбранный путь"
    );
    assert_eq!(
        shell.pane(Side::Left).location(),
        left.as_path(),
        "левая панель не двинулась"
    );
    assert_eq!(shell.active(), Side::Left, "активная панель не сменилась");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_drive_list_marks_the_current_drive() {
    // Текущий диск помечен `* `: иначе список одинаков для обеих панелей.
    let dir = work_dir("drives-mark");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let drives = Shell::drives();
    assert!(!drives.is_empty());
    let outcome = shell.open_drives(Side::Left);
    assert!(matches!(outcome, Outcome::Question(_)), "{outcome:?}");
    let items = shell.dialog().expect("список").pick_items().to_vec();
    assert_eq!(items.len(), drives.len(), "{items:?}");
    let marked: Vec<&String> = items.iter().filter(|item| item.starts_with("* ")).collect();
    assert_eq!(marked.len(), 1, "помечен ровно один диск: {items:?}");
    // Подпись диска, в котором стоит панель, — та самая, что в списке.
    let current = tn_fs::root_of(shell.pane(Side::Left).location(), &drives)
        .map(|index| tn_fs::drive_label(&drives[index]));
    assert_eq!(
        Some(marked[0].trim_start_matches("* ").to_string()),
        current
    );
    shell.dialog_cancel();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drive_that_disappeared_is_an_error_not_a_blank_pane() {
    // Диск отключился между списком и выбором — честная ошибка.
    let dir = work_dir("drives-gone");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let ghost = dir.join("ghost");
    let items = vec![ghost.display().to_string()];
    assert!(matches!(
        shell.open_pick_for(Side::Left, "Выбор диска", items),
        Outcome::Question(_)
    ));
    match shell.dialog_accept() {
        Outcome::Error(message) => assert!(message.starts_with("no-drive:"), "{message}"),
        other => panic!("ожидалась ошибка, пришло {other:?}"),
    }
    assert_eq!(shell.pane(Side::Left).location(), dir.as_path());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Рама окна: влезающее не трогается, длинное режется — путь с начала,
/// прочее с конца, и обрезка всегда видна многоточием (`UI.md` §7).
#[test]
fn the_frame_fits_text_into_its_width() {
    assert_eq!(fit("abc", 5), "abc  ");
    assert_eq!(fit("abcdef", 5), "abcd…");
    assert_eq!(fit_path_tail("/tmp/a.txt", 40), "/tmp/a.txt");
    let cut = fit_path_tail("/very/long/way/to/the/file.txt", 12);
    // Графемы неделимы: срез по знакам начинался бы с combining-знака,
    // по графемам — с целой буквы (keep=3: `éyz` целиком).
    let combined = format!("{}e\u{301}yz", "x".repeat(18));
    let cut_combined = fit_path_tail(&combined, 4);
    assert_eq!(cut_combined, "…e\u{301}yz", "combining-знак остался при базе: {cut_combined:?}");
    // ZWJ-последовательность: одна графема шириной 2, не рвётся и не считается по кускам.
    let family = "👨‍👩‍👧";
    let cut_family = fit_path_tail(&format!("/tmp/{family}/file.txt"), 16);
    assert!(
        cut_family.contains(family),
        "ZWJ-последовательность уцелела целиком: {cut_family:?}"
    );
    // Ширина рамки — в терминальных колонках: CJK не сдвигает правую границу.
    let wide = fit("日本語タイトル", 10);
    assert_eq!(wide.chars().filter(|c| *c == ' ').count(), 0, "CJK режется, а не добивается: {wide:?}");
    let wide_fit = fit("日本語", 10);
    assert_eq!(wide_fit.matches(' ').count(), 4, "3 иероглифа × 2 колонки + 4 пробела: {wide_fit:?}");
    assert_eq!(cut.chars().count(), 12, "{cut}");
    assert!(cut.starts_with('…'), "{cut}");
    assert!(cut.ends_with("file.txt"), "хвост пути важнее начала: {cut}");
    assert_eq!(pad_start("ab", 4), "  ab");
    // Строка рамы: границы и ровно `inner` колонок внутри.
    assert_eq!(frame_text("abc", 5), "│ abc   │\n");
    assert_eq!(frame_edge('┌', '┐', 8), "┌──────┐\n");
}
