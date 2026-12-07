//! Панель: курсор, отметки, сводка, порции скана.

use super::*;

#[test]
fn row_doors_reject_out_of_range_rows_without_touching_marks_or_active_side() {
    let dir = work_dir("row-doors");
    std::fs::write(dir.join("a.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Строки: `..` и a.txt — валидны 1 и 2.
    assert_eq!(shell.mark_row(0, true), Outcome::Error("bad-row".to_string()));
    assert_eq!(shell.mark_row(3, true), Outcome::Error("bad-row".to_string()));
    assert_eq!(shell.pane(Side::Left).marked_count(), 0, "отметок нет");

    let active_before = shell.active();
    assert_eq!(
        shell.click_mark(Side::Right, 99),
        Outcome::Error("bad-row".to_string())
    );
    assert_eq!(
        shell.click_range(Side::Right, 99),
        Outcome::Error("bad-row".to_string())
    );
    assert_eq!(shell.active(), active_before, "панель не переключилась");

    assert_eq!(shell.set_cursor_row(0), Outcome::Error("bad-row".to_string()));
    assert_eq!(shell.set_cursor_row(3), Outcome::Error("bad-row".to_string()));
    assert_eq!(shell.pane(Side::Left).cursor(), 0, "курсор не сдвинулся");
    assert_eq!(
        shell.click_at(Side::Right, 99),
        Outcome::Error("bad-row".to_string())
    );
    assert_eq!(shell.active(), active_before, "клик мимо строки панель не трогает");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn comparing_directories_lists_only_the_differences_and_refuses_one_directory() {
    let dir = work_dir("compare");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("левая");
    std::fs::create_dir_all(&right).expect("правая");
    std::fs::write(left.join("same.txt"), b"x").expect("файл");
    std::fs::write(right.join("same.txt"), b"x").expect("файл");
    std::fs::write(left.join("only-left.txt"), b"x").expect("файл");
    std::fs::write(right.join("only-right.txt"), b"longer").expect("файл");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    // Разные каталоги: отчёт собирается, одинаковые строки скрыты флагом.
    // Обход деревьев — работа очереди (аудит 011, A4): команда принимает задачу,
    // отчёт открывается диалогом по её завершении.
    assert!(matches!(
        shell.compare_directories(false, true),
        Outcome::Queued(_)
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    // Тело отчёта лежит в `prompt`: `text` — это поле ввода, у отчёта оно пустое.
    let body = shell
        .dialog()
        .map(|dialog| dialog.prompt.clone())
        .expect("отчёт открыт");
    assert!(body.contains("only-left.txt"), "{body}");
    assert!(body.contains("only-right.txt"), "{body}");
    assert!(!body.contains("same.txt"), "одинаковые скрыты: {body}");
    // Один каталог на обеих панелях — не сравнение, а честная ошибка.
    shell.dispatch_switch(Side::Right);
    let left_dir = shell.pane(Side::Left).location().to_path_buf();
    shell.request_scan(Side::Right, &left_dir, true, false);
    shell.settle_scans();
    assert_eq!(
        shell.compare_directories(false, false),
        Outcome::Error("same-directory".to_string())
    );
}

#[cfg(unix)]
#[test]
fn selection_save_rejects_non_utf8_paths_instead_of_lossy_round_trip() {
    use std::os::unix::ffi::OsStringExt;
    let dir = work_dir("selection-non-utf8");
    let name = std::ffi::OsString::from_vec(b"bad-\xff.txt".to_vec());
    let path = dir.join(name);
    std::fs::write(&path, b"x").expect("non-UTF8 filename");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("shell");
    shell.pane_mut(Side::Left).toggle_mark_path(&path);
    assert_eq!(
        shell.save_selection_file(false),
        Outcome::Error("selection-path-not-utf8".into())
    );
    assert!(
        !dir.join(SELECTION_FILE).exists(),
        "rejected data is not written"
    );
}

#[test]
fn a_selection_result_from_a_different_tab_is_ignored_without_changing_marks() {
    let dir = work_dir("selection-stale-tab");
    let keep = dir.join("keep.txt");
    let stale = dir.join("stale.txt");
    std::fs::write(&keep, b"keep").expect("keep file");
    std::fs::write(&stale, b"stale").expect("stale file");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("shell");
    shell.left.open(dir.clone());
    shell.pane_mut(Side::Left).toggle_mark_path(&keep);
    let before = shell.pane(Side::Left).mark_paths();
    let stale_results = [
        crate::jobs::SelectionDone {
            side: Side::Left,
            tab_index: 0,
            location: dir.clone(),
            epoch: shell.scan_epoch[Side::Left.index()],
            paths: vec![stale.clone()],
        },
        crate::jobs::SelectionDone {
            side: Side::Left,
            tab_index: 1,
            location: dir.join("moved"),
            epoch: shell.scan_epoch[Side::Left.index()],
            paths: vec![stale.clone()],
        },
        crate::jobs::SelectionDone {
            side: Side::Left,
            tab_index: 1,
            location: dir.clone(),
            epoch: shell.scan_epoch[Side::Left.index()].wrapping_sub(1),
            paths: vec![stale.clone()],
        },
        crate::jobs::SelectionDone {
            side: Side::Right,
            tab_index: 0,
            location: dir.clone(),
            epoch: shell.scan_epoch[Side::Right.index()],
            paths: vec![stale],
        },
    ];
    for result in stale_results {
        assert_eq!(shell.apply_selection_done(result), Outcome::Done);
    }
    assert_eq!(shell.pane(Side::Left).mark_paths(), before);
    assert_eq!(shell.stats().stale, 4);
}

#[test]
fn worker_selection_result_is_discarded_after_the_panel_switches_tabs() {
    let dir = work_dir("selection-worker-stale-tab");
    let keep = dir.join("keep.txt");
    let selected = dir.join("selected.txt");
    std::fs::write(&keep, b"keep").expect("keep file");
    std::fs::write(&selected, b"selected").expect("selected file");
    let encoded = serde_json::to_string(&vec![selected.to_string_lossy().into_owned()])
        .expect("selection json");
    std::fs::write(
        dir.join(SELECTION_FILE),
        format!("#TN-SELECTION-2\n{encoded}"),
    )
    .expect("selection file");

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("shell");
    shell.settle_scans();
    shell.pane_mut(Side::Left).toggle_mark_path(&keep);
    let original_tab = shell.left.active_index();
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));

    // Не опрашиваем очередь до смены вкладки: worker может успеть закончить, но его
    // результат ещё не применён UI-потоком. Это проверяет именно handoff worker → UI.
    shell.left.open(dir.clone());
    shell.request_scan(Side::Left, &dir, true, false);
    shell.settle_scans();
    assert_eq!(shell.left.active_index(), original_tab + 1);
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );

    assert!(!shell.pane(Side::Left).is_marked(&selected));
    assert_eq!(shell.stats().stale, 1);
    shell.left.prev();
    assert!(
        shell.pane(Side::Left).is_marked(&keep),
        "старые отметки живы"
    );
}

#[test]
fn selection_file_v2_round_trips_special_unicode_paths_and_refuses_oversize_atomically() {
    let dir = work_dir("selection-v2-special");
    // Windows запрещает перевод строки и управляющие символы в имени файла
    // (`InvalidFilename`, код 123; таб — 0x09 — под тем же запретом), поэтому там
    // проверяются пробелы, `%` и юникод — то, что ломало разбор сильнее всего.
    // Пробел в конце имени Windows молча срезает: файл создаётся под другим именем,
    // и отметка, поставленная по исходному пути, перестаёт находиться.
    // На остальных системах имя берётся со всем «мусором», включая `\n` и таб.
    #[cfg(not(windows))]
    let name = " leading\t%Ω\n tail.txt ";
    #[cfg(windows)]
    let name = " leading %Ω tail.txt";
    let path = dir.join(name);
    std::fs::write(&path, b"x").expect("file with whitespace, percent and unicode");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("shell");
    assert!(shell.pane_mut(Side::Left).toggle_mark_path(&path));

    assert!(matches!(
        shell.save_selection_file(false),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    let serialized = std::fs::read_to_string(dir.join(SELECTION_FILE)).expect("selection file");
    assert!(serialized.starts_with("#TN-SELECTION-2\n"));

    shell.pane_mut(Side::Left).clear_marks();
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert_eq!(shell.pane(Side::Left).mark_paths(), vec![path.clone()]);

    // A valid file exactly at the byte limit is read; empty input is diagnosed by the parser,
    // and the existing mark remains unchanged.
    std::fs::write(dir.join(SELECTION_FILE), vec![b'\n'; 1_048_576])
        .expect("exact-limit selection");
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));
    let exact = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        matches!(&exact, Outcome::Error(error) if error == "selection-empty"),
        "{exact:?}"
    );
    assert_eq!(shell.pane(Side::Left).mark_paths(), vec![path.clone()]);

    // A too-large replacement fails in the worker without partially or fully replacing marks.
    std::fs::write(dir.join(SELECTION_FILE), vec![b'x'; 1_048_577]).expect("oversize selection");
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));
    let oversized = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        matches!(&oversized, Outcome::Error(error) if error != "selection-empty"),
        "{oversized:?}"
    );
    assert_eq!(shell.pane(Side::Left).mark_paths(), vec![path.clone()]);

    // Damaged v2 data also fails before `restore_marks`.
    std::fs::write(dir.join(SELECTION_FILE), "#TN-SELECTION-2\\n{broken")
        .expect("broken selection");
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Error(_)
    ));
    assert_eq!(shell.pane(Side::Left).mark_paths(), vec![path]);
}

#[test]
fn the_selection_survives_a_round_trip_through_the_file() {
    let dir = work_dir("selection");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    // Отмечено два из трёх: третий обязан остаться неотмеченным.
    assert!(matches!(shell.mark_mask("a.txt"), Outcome::Done));
    assert!(matches!(shell.mark_mask("c.txt"), Outcome::Done));
    assert!(matches!(
        shell.save_selection_file(false),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    let saved = std::fs::read_to_string(dir.join(SELECTION_FILE)).expect("файл выделения");
    assert!(
        saved.contains("a.txt") && saved.contains("c.txt"),
        "{saved}"
    );
    assert!(!saved.contains("b.txt"), "{saved}");

    shell.pane_mut(Side::Left).clear_marks();
    assert_eq!(shell.pane(Side::Left).marked_count(), 0, "отметки сняты");
    assert!(matches!(shell.load_selection_file(), Outcome::Queued(_)));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert_eq!(
        shell.pane(Side::Left).marked_count(),
        2,
        "из файла вернулись обе отметки"
    );

    // ANSI-вариант: ASCII-безопасные пути и `\\r\\n` — и то же содержимое.
    assert!(matches!(
        shell.save_selection_file(true),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Error(_)
    ));
    assert_eq!(
        std::fs::read_to_string(dir.join(SELECTION_FILE)).expect("unchanged"),
        saved
    );
    std::fs::remove_file(dir.join(SELECTION_FILE)).expect("explicitly remove old selection");
    assert!(matches!(
        shell.save_selection_file(true),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    let ansi = std::fs::read(dir.join(SELECTION_FILE)).expect("файл выделения");
    assert!(
        ansi.windows(2).any(|pair| pair == b"\r\n"),
        "переводы строк ANSI"
    );
    assert!(ansi.iter().all(u8::is_ascii), "в ANSI-файле только ASCII");
}

/// Битый документ, открытый с диска, показывает место ошибки без правок.
#[test]
fn a_broken_document_on_disk_shows_the_error_at_once() {
    let dir = work_dir("check-broken");
    let path = dir.join("data.json");
    std::fs::write(&path, b"{\n  \"a\": ,\n}\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    match shell.editor_check().cloned() {
        Some(tn_core::check::CheckStatus::Invalid { error, .. }) => {
            assert_eq!(error.line, 2, "ошибка на второй строке");
        }
        other => panic!("ожидалась ошибка, а пришло {other:?}"),
    }
    assert_eq!(shell.editor_error_line(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reload_keeps_the_search_and_the_colour_choice() {
    // `F5` перечитывает файл, но состояние просмотра — наше, а не файловое:
    // выключенные цвета не включаются обратно, а найденное остаётся найдённым.
    let dir = work_dir("viewer-reload");
    let file = dir.join("ansi.log");
    let text: String = (1..=20)
        .map(|n| {
            if n == 7 {
                format!("\u{1b}[31mneedle\u{1b}[0m {n}\n")
            } else {
                format!("line {n}\n")
            }
        })
        .collect();
    std::fs::write(&file, text.as_bytes()).expect("файл");

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert!(matches!(shell.open_view_path(&file), Outcome::Done));
    assert!(
        shell.viewer_has_ansi(),
        "в файле есть escape-последовательности"
    );
    assert!(shell.viewer_ansi_enabled(), "цвета есть — показываем их");

    assert_eq!(shell.viewer_set_ansi(false), Outcome::Done);
    assert_eq!(shell.viewer_search("needle"), Outcome::Done);
    assert_eq!(shell.viewer().expect("открыт").matches(), 1);

    assert_eq!(shell.viewer_reload(), Outcome::Done);
    assert!(
        !shell.viewer_ansi_enabled(),
        "выключенные цвета не включаются обратно после F5"
    );
    let viewer = shell.viewer().expect("открыт");
    assert_eq!(viewer.matches(), 1, "запрос переживает перечитывание");
    assert_eq!(viewer.current_match(), Some(1));
    assert!(
        shell
            .viewer_rows()
            .iter()
            .any(|row| row.text.contains("needle") && !row.text.contains('\u{1b}')),
        "файл перечитан и показывает текст без кодов: {:?}",
        shell.viewer_rows()
    );
}

#[test]
fn a_file_that_appeared_from_outside_needs_no_refresh_in_the_window() {
    // Отпечаток каталога: чужой файл виден без `F2` (M7). В протоколе этого нет
    // намеренно — там `screen` обязан быть повторяемым.
    let dir = work_dir("watch");
    std::fs::write(dir.join("before.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Первый взгляд только запоминает отпечаток: сравнивать ещё не с чем.
    assert!(!shell.watch_now(), "первый снимок ничего не перечитывает");
    let before = shell.pane(Side::Left).rows().len();

    std::thread::sleep(Duration::from_millis(5));
    std::fs::write(dir.join("appeared.txt"), b"x").expect("чужой файл");
    assert!(shell.watch_now(), "изменение каталога замечено");
    shell.settle_scans();

    let rows = shell.pane(Side::Left).rows();
    assert_eq!(rows.len(), before + 1, "список перечитан сам");
    assert!(
        rows.iter().any(|entry| entry.display() == "appeared.txt"),
        "новый файл на месте"
    );
    // Второй взгляд без изменений ничего не перечитывает.
    assert!(!shell.watch_now(), "без изменений — без чтения");
}

#[test]
fn a_catalog_that_stops_reading_half_way_says_the_list_is_incomplete() {
    // Прежде чтение, упавшее после первой партии, оставляло в панели префикс
    // каталога, а причина уходила только в `stats.errors`: ожидающий получал `Ok` и видел
    // «список», которого на диске нет.
    let dir = work_dir("scan-partial");
    let entry = |name: &str| {
        tn_core::entry::FileEntry::new(
            dir.join(name),
            tn_core::entry::EntryKind::File,
            1,
            None,
            None,
        )
    };
    let files: Vec<tn_core::entry::FileEntry> = vec![entry("a.txt")];
    let mut shell = Shell::with_scans(
        &dir,
        &dir,
        ScanPool::new(Box::new(
            move |path: &Path,
                  emit: &mut dyn FnMut(Vec<tn_core::entry::FileEntry>, bool) -> bool| {
                // Одна партия — и отказ: ровно тот случай, когда список выглядит законченным.
                emit(files.clone(), false);
                Err(tn_fs::FsError::Io {
                    path: Some(path.to_path_buf()),
                    message: "каталог оборвался".to_string(),
                })
            },
        )),
    )
    .expect("оболочка");
    shell.settle_scans();

    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|row| row.display() == "a.txt"),
        "партия дошла до панели: {:?}",
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|row| row.display().to_string())
            .collect::<Vec<_>>()
    );
    let hint = shell.hint_line();
    assert!(
        hint.contains("список неполон"),
        "подсказка говорит, что список оборван: {hint}"
    );
    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state — JSON");
    let partial = &state["left"]["scan_partial"];
    assert!(
        partial
            .as_str()
            .is_some_and(|text| text.contains("каталог оборвался")),
        "в state — причина, а не пусто: {partial}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_panel_scrollbar_fraction_moves_the_window_and_pulls_the_cursor_inside() {
    let dir = work_dir("panel-scrollbar");
    for index in 0..60 {
        std::fs::write(dir.join(format!("f{index:02}.txt")), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.set_window_rows(10);
    // 61 строка списка: `..` и 60 файлов; 51 — самый большой верх окна.
    assert_eq!(shell.panel_scroll_fraction(Side::Left, 0.5), Outcome::Done);
    let pane = shell.pane(Side::Left);
    assert_eq!(
        pane.scroll(),
        26,
        "половина хода: (61 − 10) / 2 с округлением"
    );
    assert_eq!(
        pane.cursor(),
        26,
        "курсор подтянут в окно, а не остался за экраном"
    );

    // Stacked-режим даёт панели пять строк: верх окна должен считаться по ним,
    // а не по полной высоте основного окна (10 строк).
    assert_eq!(
        shell.panel_scroll_fraction_with_rows(Side::Left, 0.5, 5),
        Outcome::Done
    );
    let pane = shell.pane(Side::Left);
    assert_eq!(
        pane.scroll(),
        28,
        "половина хода при 5 строках: (61 − 5) / 2"
    );
    assert!(pane.cursor() >= 28 && pane.cursor() < 33);

    // Край полосы — нижняя страница; курсор тоже внутри окна.
    assert_eq!(shell.panel_scroll_fraction(Side::Left, 1.0), Outcome::Done);
    let pane = shell.pane(Side::Left);
    assert_eq!(pane.scroll(), 51, "ползунок внизу — последняя страница");
    assert!(
        pane.cursor() >= pane.scroll() && pane.cursor() < pane.scroll() + 10,
        "курсор виден: cursor {} scroll {}",
        pane.cursor(),
        pane.scroll()
    );

    // Наверх — окно в начале, курсор не уезжает за список.
    assert_eq!(shell.panel_scroll_fraction(Side::Left, 0.0), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).scroll(), 0);
    assert!(shell.pane(Side::Left).cursor() < 10);

    // Дробь вне полосы прижимается к краю, а NaN — не координата мыши, а отказ.
    assert_eq!(shell.panel_scroll_fraction(Side::Left, 2.0), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).scroll(), 51);
    assert_eq!(
        shell.panel_scroll_fraction(Side::Left, f64::NAN),
        Outcome::Error("invalid-scroll-fraction".to_string())
    );
}
