//! Вид панели: сортировка, фильтр, режимы, подсказка, рама.

use super::*;

/// Нижняя строка панели говорит, сколько осталось на её томе, а `state`
/// отдаёт это числом рядом с путём панели. Ответа нет — молчание и `null`,
/// а не ноль: ноль читается как «места нет».
#[test]
fn the_pane_knows_how_much_space_is_left_on_its_volume() {
    let dir = work_dir("free-space");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    // До первого кадра поток ещё не спрашивали: ни `status`, ни нижняя строка не выдумывают `0`.
    assert!(!shell.status().contains(" · free "), "{}", shell.status());
    let before: serde_json::Value =
        serde_json::from_str(&shell.state_json()).expect("state — JSON");
    assert!(before["left"]["free"].is_null(), "{before}");

    // Ответ считает отдельный поток, поэтому ждём его тиками — как окно.
    let start = Instant::now();
    while shell.free_space(Side::Left).is_none() && start.elapsed() < Duration::from_secs(3) {
        shell.tick();
        std::thread::sleep(Duration::from_millis(20));
    }
    match shell.free_space(Side::Left) {
        Some(bytes) => {
            assert!(bytes > 0, "ноль читался бы как «места нет»");
            let summary = shell.pane_summary(Side::Left);
            assert!(summary.contains("свободно"), "{summary}");
            let status = shell.status();
            assert!(status.contains(" · free "), "{status}");
            let state: serde_json::Value =
                serde_json::from_str(&shell.state_json()).expect("state — JSON");
            assert_eq!(state["left"]["free"], serde_json::json!(bytes), "{state}");
        }
        // Нет утилиты или прав — честное «не знаю»: строка молчит, `state` — `null`.
        None => {
            let summary = shell.pane_summary(Side::Left);
            assert!(!summary.contains("свободно"), "{summary}");
            let status = shell.status();
            assert!(!status.contains(" · free "), "{status}");
            let state: serde_json::Value =
                serde_json::from_str(&shell.state_json()).expect("state — JSON");
            assert!(state["left"]["free"].is_null(), "{state}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn marks_of_one_pane_are_not_visible_in_the_other() {
    // Обе панели стоят в одном каталоге — так было на скриншоте, где отметки
    // выглядели красными в обеих. Снимок каждой панели отвечает только за себя.
    let dir = work_dir("marks-side");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    let _ = shell.dispatch_switch(Side::Right);
    let _ = shell.dispatch(Command::MarkDownExtend);
    let _ = shell.dispatch(Command::MarkDownExtend);

    let marked = |side: Side| -> Vec<String> {
        shell
            .snapshot(side)
            .rows
            .into_iter()
            .filter(|row| row.marked)
            .map(|row| row.name)
            .collect()
    };
    assert_eq!(
        marked(Side::Left),
        Vec::<String>::new(),
        "левая панель чиста"
    );
    assert_eq!(marked(Side::Right).len(), 2, "отмечено в правой");
}

#[test]
fn the_quick_filter_applies_while_you_type_and_esc_takes_it_away() {
    // `Ctrl+S` — диалог, а не отдельный режим ввода: приоритет ввода и порядок
    // `Esc` остаются одни на всё приложение (I20), а список меняется на набор.
    let dir = work_dir("filter");
    for name in ["apple.txt", "banana.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    match shell.dispatch(Command::FocusFilter) {
        Outcome::Question(title) => assert_eq!(title, "Быстрый фильтр"),
        other => panic!("ожидался диалог фильтра, пришло {other:?}"),
    }
    shell.dialog_type("app");
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(names.iter().any(|name| name == "apple.txt"), "{names:?}");
    assert!(!names.iter().any(|name| name == "banana.txt"), "{names:?}");
    assert_eq!(
        shell.pane(Side::Left).filter(),
        "app",
        "фильтр уже применён"
    );

    // `Esc` — это «снять фильтр», а не «оставить как было».
    let _ = shell.dialog_cancel();
    assert_eq!(shell.pane(Side::Left).filter(), "", "фильтр снят");
    assert_eq!(shell.pane(Side::Left).rows().len(), 3, "оба файла и `..`");
}

#[test]
fn changing_tabs_cancels_a_stale_scan_before_its_partial_list_can_apply() {
    let root = work_dir("stale-branch-tab");
    let first = root.join("first");
    let second = root.join("second");
    std::fs::create_dir_all(&first).expect("first directory");
    std::fs::create_dir_all(&second).expect("second directory");
    let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started_worker = started.clone();
    let gate = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gate_worker = gate.clone();
    let call_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_worker = call_count.clone();
    let first_worker = first.clone();
    let pool = ScanPool::new(Box::new(move |path, emit| {
        let call = calls_worker.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if call >= 2 && path == first_worker {
            started_worker.store(true, std::sync::atomic::Ordering::SeqCst);
            while !gate_worker.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let name = if path == first_worker {
            "stale.txt"
        } else {
            "current.txt"
        };
        let entry = tn_core::entry::FileEntry::new(
            path.join(name),
            tn_core::entry::EntryKind::File,
            1,
            None,
            None,
        );
        emit(vec![entry], true);
        Ok(())
    }));
    let mut shell = Shell::with_scans(&first, &first, pool).expect("shell");
    shell.request_scan(Side::Left, &first, false, false);
    let deadline = Instant::now();
    while !started.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(
            deadline.elapsed() < Duration::from_secs(5),
            "first scan did not start"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    shell.left.open(second.clone());
    shell.scan_active_tab_if_needed(Side::Left);
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    shell.settle_scans();

    assert_eq!(shell.pane(Side::Left).location(), second);
    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|row| row.path().ends_with("current.txt"))
    );
    assert!(
        !shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|row| row.path().ends_with("stale.txt"))
    );
    assert_eq!(
        shell.stats().errors,
        0,
        "отмена устаревшего скана не ошибка панели"
    );
}

#[test]
fn a_frame_drains_with_a_budget_and_says_when_more_is_waiting() {
    // Кадр окна не разбирает всё подряд: берёт ответы, пока не вышло время,
    // и говорит `more`, чтобы окно попросило следующий кадр.
    let dir = work_dir("frame");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.request_scan(Side::Left, &dir, false, false);

    let start = Instant::now();
    let mut batches = 0usize;
    while start.elapsed() < Duration::from_secs(5) {
        let tick = shell.tick_budgeted(Duration::from_millis(1));
        batches += tick.batches;
        if !tick.more {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(batches >= 1, "партия применена кадром");
    assert!(!shell.has_pending_work(), "работа кончилась");
    assert!(shell.stats().batches >= 1, "счётчик партий виден в stats");
    assert_eq!(shell.pane(Side::Left).rows().len(), 4, "три файла и `..`");
}

#[test]
fn the_first_batch_makes_the_pane_live_and_the_rest_extends_it() {
    // Двухфазная выдача (GAPS §5.2): панель показывает первую партию, не
    // дожидаясь конца каталога. Ответы подаются напрямую, поэтому тест не
    // зависит от скорости диска и не ловит гонку.
    let dir = work_dir("batches");
    for name in ["m-one.txt", "m-two.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    let epoch = shell.scan_epoch[Side::Left.index()] + 1;
    shell.scan_epoch[Side::Left.index()] = epoch;
    shell.pending_scans.push(PendingScan {
        side: Side::Left,
        path: dir.clone(),
        epoch,
        record: false,
        waiter: true,
        moving: false,
        applied: false,
        tree: false,
        cursor_before_scan: None,
    });

    // Первая партия: две строки и `..`.
    let batch = |names: &[&str], last: bool| {
        let entries = names
            .iter()
            .map(|name| {
                tn_core::entry::FileEntry::new(
                    dir.join(name),
                    tn_core::entry::EntryKind::File,
                    1,
                    None,
                    None,
                )
            })
            .collect();
        scans::Answer::batch(dir.clone(), epoch, entries, last)
    };
    shell.apply_answer(batch(&["m-one.txt", "m-two.txt"], false), false);
    assert_eq!(
        shell.pane(Side::Left).rows().len(),
        3,
        "первая партия уже на панели"
    );
    assert!(
        !shell.finished_scans.is_empty(),
        "ожидающий получил ответ на первой партии"
    );
    assert!(shell.has_pending_scans(), "чтение ещё идёт");

    // Курсор стоит на втором файле; следующая партия приносит новые имена —
    // одно встанет перед ним, другое после: курсор обязан остаться на том же файле.
    // Партии настоящего сканирования не повторяются: каждая запись приходит один раз.
    shell.set_cursor_row(2);
    let before = shell
        .pane(Side::Left)
        .cursor_path()
        .map(|path| path.to_path_buf());
    shell.apply_answer(batch(&["a-late.txt", "m-three.txt"], false), false);
    assert_eq!(
        shell
            .pane(Side::Left)
            .cursor_path()
            .map(|path| path.to_path_buf()),
        before,
        "курсор держится за путь, а не за номер строки"
    );
    assert_eq!(
        shell.pane(Side::Left).rows().len(),
        5,
        "партии дополняют список"
    );

    // Последняя партия закрывает чтение.
    shell.apply_answer(batch(&["z-last.txt"], true), false);
    assert_eq!(shell.pane(Side::Left).rows().len(), 6);
    assert!(!shell.has_pending_scans(), "конец чтения снял запрос");
    // Ни одна партия не принесла запись повторно: строк ровно столько же, сколько имён.
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "дублей между партиями нет: {names:?}");
}

#[test]
fn a_failed_scan_reports_the_error_to_the_caller_and_leaves_the_pane_alone() {
    let dir = work_dir("missing");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let before = shell.pane(Side::Left).location().to_path_buf();
    let outcome = shell.navigate(Side::Left, &dir.join("no-such-dir"));
    assert!(
        matches!(&outcome, Outcome::Error(message) if message.contains("not-found") || message.contains("directory")),
        "ошибка перехода обязана прозвучать: {outcome:?}"
    );
    assert_eq!(
        shell.pane(Side::Left).location(),
        before,
        "неудачный переход не оставляет панель на полпути"
    );
}

#[test]
fn brief_and_detailed_views_change_what_thes_screen_shows() {
    // `Ctrl+F1`/`Ctrl+F2`: в кратком режиме колонок размера и даты нет,
    // и это видно в общем экране, а не только в поле модели.
    let dir = work_dir("view");
    std::fs::write(dir.join("big.bin"), vec![0u8; 4096]).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let detailed = shell.render_opts(true);
    assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
    assert!(
        detailed.contains("4096"),
        "в подробном режиме размер виден: {detailed}"
    );
    assert_eq!(shell.dispatch(Command::ViewBrief), Outcome::Done);
    let brief = shell.render_opts(true);
    assert_eq!(shell.pane(Side::Left).view().id(), "brief");
    let left_half = brief
        .split("---- right ----")
        .next()
        .expect("левая панель в экране");
    let narrow: Vec<&str> = left_half
        .lines()
        .filter(|line| line.contains("big.bin"))
        .collect();
    assert_eq!(narrow.len(), 1, "{brief}");
    assert!(
        !narrow[0].contains("4096"),
        "в кратком нет колонки размера: {narrow:?}"
    );
    assert!(!narrow[0].contains("2026"), "и даты тоже нет: {narrow:?}");
    assert_eq!(shell.dispatch(Command::ViewDetailed), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_marked_pair_shows_mixed_bits_and_writes_only_the_touched_one() {
    // Пачка файлов: у одного бит есть, у другого нет — в окне «разное».
    // Тронутая галочка применяется ко всем, нетронутая — ни к кому: у пачки
    // «разное» нельзя записать как «выключено» (иначе бит пропадёт у тех, у кого был).
    use std::os::unix::fs::PermissionsExt as _;
    let dir = work_dir("props-mixed");
    let one = dir.join("one.txt");
    let two = dir.join("two.txt");
    std::fs::write(&one, b"1").expect("файл");
    std::fs::write(&two, b"2").expect("файл");
    // Разные в двух местах: `g-w` (нет у первого) и `o-w` (нет у второго).
    std::fs::set_permissions(&one, std::fs::Permissions::from_mode(0o646)).expect("права");
    std::fs::set_permissions(&two, std::fs::Permissions::from_mode(0o664)).expect("права");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(
        shell.mark_mask("*.txt"),
        Outcome::Done,
        "отмечены оба файла"
    );
    assert!(matches!(
        shell.dispatch(Command::Properties),
        Outcome::Question(_)
    ));
    let mixed: Vec<String> = shell
        .dialog()
        .expect("окно")
        .rows()
        .iter()
        .filter(|row| row.check_value() == Some(tn_core::dialog::CheckValue::Mixed))
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(
        mixed,
        ["g-w", "o-w"],
        "разными оказались только права группы и остальных: {mixed:?}"
    );
    // Трогаем только `g-w`: «разное» по нажатию становится «есть» у всех.
    // Цели при открытии переезжают в pending слота диалога, поле оболочки пусто.
    let slot_targets = match &shell.dialogs.last().expect("слот диалога").pending {
        PendingAction::Properties { targets, .. } => targets.len(),
        _ => 0,
    };
    assert_eq!(slot_targets, 2, "окно открылось на пачке отмеченных");
    cursor_to_row(&mut shell, "g-w");
    assert_eq!(shell.dialog_toggle_row(), Outcome::Done);
    assert!(matches!(shell.dialog_accept(), Outcome::Question(_)));
    assert_eq!(
        tn_fs::permissions(&one).expect("права").mode & 0o777,
        0o666,
        "тронутый бит применён первому"
    );
    assert_eq!(
        tn_fs::permissions(&two).expect("права").mode & 0o777,
        0o664,
        "нетронутый `o-w` остался как был"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn properties_reject_a_replaced_object_before_applying() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = work_dir("props-replaced");
    let selected = dir.join("item.txt");
    let original = dir.join("saved");
    std::fs::write(&selected, b"original").unwrap();
    let mut shell = Shell::new(&dir).unwrap();
    shell.settle_scans();
    assert_eq!(shell.mark_mask("*.txt"), Outcome::Done);
    assert!(matches!(
        shell.dispatch(Command::Properties),
        Outcome::Question(_)
    ));
    cursor_to_row(&mut shell, "u-w");
    assert_eq!(shell.dialog_toggle_row(), Outcome::Done);
    std::fs::rename(&selected, &original).unwrap();
    std::fs::write(&selected, b"foreign object").unwrap();
    std::fs::set_permissions(&selected, std::fs::Permissions::from_mode(0o640)).unwrap();
    let result = shell.dialog_accept();
    assert!(
        matches!(result, Outcome::Error(ref message) if message.contains("element-changed")),
        "{result:?}"
    );
    assert_eq!(
        std::fs::metadata(&selected).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reverse_sort_turns_the_direction_without_changing_the_key() {
    // «В обратном порядке» — не новая сортировка, а перевёрнутое направление
    // текущей: первая строка списка меняется, ключ остаётся.
    let dir = work_dir("reverse");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let ascending = shell.pane(Side::Left).sort().ascending;
    let first = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .find(|entry| !entry.is_dir())
        .map(|entry| entry.name().to_string_lossy().to_string());
    assert_eq!(shell.dispatch(Command::ReverseSort), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).sort().ascending, !ascending);
    let after = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .find(|entry| !entry.is_dir())
        .map(|entry| entry.name().to_string_lossy().to_string());
    assert_ne!(first, after, "порядок перевернулся");
    let _ = std::fs::remove_dir_all(&dir);
}

// Бумага и режим чтения

/// Режим чтения включается и выключается одной дверью, а перенос возвращается тем, каким был:
/// в узкой колонке он включён принудительно, и при выходе возвращается исходный режим.
#[test]
fn reading_mode_forces_the_wrap_and_returns_the_previous_one() {
    let dir = work_dir("reading-mode");
    std::fs::write(dir.join("long.txt"), "первая строка\nвторая строка\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "long.txt");
    assert_eq!(shell.dispatch(Command::View), Outcome::Done);
    assert!(!shell.wrap_enabled(), "перенос по умолчанию выключен");
    assert!(!shell.reading_mode());

    // Включили: режим и перенос — сразу, и это видно модели.
    assert_eq!(shell.dispatch(Command::ToggleReadingMode), Outcome::Done);
    assert!(shell.reading_mode());
    assert!(
        shell.wrap_enabled(),
        "в колонке 760 px длинная строка уехала бы за край"
    );

    // Выключили: перенос вернулся к прежнему значению, а не остался включённым.
    assert_eq!(shell.dispatch(Command::ToggleReadingMode), Outcome::Done);
    assert!(!shell.reading_mode());
    assert!(!shell.wrap_enabled(), "перенос вернулся прежним");

    // Повторное включение при уже включённом переносе ничего не портит.
    assert_eq!(shell.wrap_toggle(), Outcome::Done);
    assert!(shell.wrap_enabled());
    assert_eq!(shell.set_reading_mode(true), Outcome::Done);
    assert_eq!(shell.set_reading_mode(false), Outcome::Done);
    assert!(
        shell.wrap_enabled(),
        "перенос был включён до режима — он и остался"
    );

    // Без окна режима нет: пустая просьба не создаёт состояние, которого не к чему приложить.
    assert_eq!(shell.viewer_close(), Outcome::Done);
    assert_eq!(
        shell.set_reading_mode(true),
        Outcome::Error("no-text-window".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Бумага ходит по кругу тремя положениями и всегда возвращается в `system`: окно не должно
/// остаться с чужим фоном после третьего нажатия.
#[test]
fn the_paper_cycles_through_three_states_and_back() {
    use tn_core::textwin::TextPaper;
    let dir = work_dir("paper");
    let mut shell = Shell::new(&dir).expect("оболочка");
    assert_eq!(
        shell.text_paper(),
        TextPaper::System,
        "по умолчанию — тема ОС"
    );
    assert_eq!(shell.cycle_text_paper(), Outcome::Done);
    assert_eq!(shell.text_paper(), TextPaper::Dark);
    assert_eq!(shell.cycle_text_paper(), Outcome::Done);
    assert_eq!(shell.text_paper(), TextPaper::Light);
    assert_eq!(shell.cycle_text_paper(), Outcome::Done);
    assert_eq!(shell.text_paper(), TextPaper::System, "круг замкнулся");
    // Имена — те же, что в протоколе: одна таблица на `state`, меню и `view paper`.
    assert_eq!(TextPaper::parse("dark"), Some(TextPaper::Dark));
    assert_eq!(TextPaper::parse("system"), Some(TextPaper::System));
    assert_eq!(TextPaper::parse("light"), Some(TextPaper::Light));
    assert_eq!(TextPaper::parse("sepia"), None, "четвёртой бумаги нет");
}
