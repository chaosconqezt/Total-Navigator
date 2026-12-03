//! Операции, свойства, атрибуты, даты, части, сравнение, контрольные суммы — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn a_scan_that_arrives_after_the_pane_moved_elsewhere_is_dropped() {
    // Правило I3 на настоящей оболочке: два перехода подряд, ответ на первый
    // приходит позже (или раньше — неважно) и не имеет права подменить панель.
    let dir = work_dir("stale");
    let first = dir.join("first");
    let second = dir.join("second");
    std::fs::create_dir_all(&first).expect("первый");
    std::fs::create_dir_all(&second).expect("второй");
    std::fs::write(first.join("only-in-first.txt"), b"a").expect("файл");
    std::fs::write(second.join("one.txt"), b"b").expect("файл");
    std::fs::write(second.join("two.txt"), b"c").expect("файл");

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.request_scan(Side::Left, &first, true, false);
    shell.request_scan(Side::Left, &second, true, false);
    shell.settle_scans();

    assert_eq!(shell.pane(Side::Left).location(), second);
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(names.contains(&"one.txt".to_string()), "{names:?}");
    assert!(
        !names.contains(&"only-in-first.txt".to_string()),
        "ответ про первый каталог не применился: {names:?}"
    );
    assert_eq!(
        shell.stats.stale, 1,
        "отброшенный ответ посчитан, а не забыт"
    );
}

#[test]
fn the_window_size_comes_from_the_frontend_and_moves_paging_with_it() {
    // Высокое окно — это не косметика: от числа видимых строк зависит, куда
    // уедет курсор при `PgDn` и удержится ли он в окне при колесе. Раньше
    // модель всегда считала окно из 12 строк (это число протокола), и в
    // высоком окне курсор прятался за нижним краем.
    let dir = work_dir("window-rows");
    for index in 0..60 {
        std::fs::write(dir.join(format!("f{index:02}.txt")), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(
        shell.window_rows(),
        12,
        "умолчание — окно текстового экрана"
    );

    shell.set_window_rows(30);
    assert_eq!(shell.window_rows(), 30);
    shell.dispatch(Command::PageDown);
    // Строка 0 — `..`: шаг страницы равен числу видимых строк.
    assert_eq!(shell.pane(Side::Left).cursor(), 30, "страница = окно");

    // Колесо держит курсор внутри окна такой же высоты.
    shell.set_cursor_row(45);
    shell.scroll(3);
    let pane = shell.pane(Side::Left);
    assert!(
        pane.cursor() >= pane.scroll() && pane.cursor() < pane.scroll() + 30,
        "курсор в окне из 30 строк: cursor {} scroll {}",
        pane.cursor(),
        pane.scroll()
    );

    // Число строк не выходит за разумные пределы и не обнуляется.
    shell.set_window_rows(0);
    assert_eq!(shell.window_rows(), 1);
    shell.set_window_rows(10_000);
    assert_eq!(shell.window_rows(), 500);
}

#[test]
fn the_hint_line_names_the_marks_and_the_step_undo_would_take() {
    // Строка состояния окна собирается здесь, а не во вьюхе: иначе окно и
    // протокол считали бы по-своему (I16).
    let dir = work_dir("hint");
    std::fs::write(dir.join("a.txt"), b"12345").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.hint_line(), "", "пустая сессия ничего не обещает");

    // Отметка попадает в сводку с весом. Единица — та же, что у панели и
    // протокола (`tn_core::units`): `5 Б`, а не `5 B`.
    shell.mark_mask("*.txt");
    assert!(
        shell.hint_line().contains("отмечено 1 (5 Б)"),
        "{}",
        shell.hint_line()
    );

    // Создание каталога — шаг, который `Ctrl+Z` уберёт.
    let outcome = shell.create_dir_here("made");
    assert_eq!(outcome, Outcome::Done);
    let hint = shell.hint_line();
    assert!(hint.contains("отменить: mkdir"), "{hint}");

    // Отмена возвращает назад: журнал пуст, обещания нет.
    shell.settle_scans();
    assert_eq!(shell.undo(), Outcome::Queued(1));
    shell.wait_jobs(Duration::from_secs(5));
    assert_eq!(shell.undo_steps(), 0);
    assert!(!dir.join("made").exists(), "созданное убрано отменой");
    assert!(
        !shell.hint_line().contains("отменить"),
        "{}",
        shell.hint_line()
    );
}

#[test]
fn marks_move_in_a_ring_and_nothing_marked_is_a_soft_error() {
    // `next_marked`/`previous_marked` — перенос через край: с последней
    // отмеченной на первую, и обратно. Без отметок — ошибка, не падение.
    let dir = work_dir("marks");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(
        shell.dispatch(Command::NextMarked),
        Outcome::Error("nothing-marked".to_string())
    );
    shell.dispatch(Command::MarkFiles);
    let count = shell.pane(Side::Left).marked().len();
    assert_eq!(count, 3, "отмечены все файлы");
    cursor_to(&mut shell, "one.txt");
    shell.dispatch(Command::NextMarked);
    // Строки по имени: после «one.txt» идёт «three.txt», а не «two.txt».
    assert_eq!(
        shell
            .pane(Side::Left)
            .cursor_entry()
            .map(|entry| entry.name().to_string_lossy().to_string())
            .as_deref(),
        Some("three.txt")
    );
    shell.dispatch(Command::PreviousMarked);
    assert_eq!(
        shell
            .pane(Side::Left)
            .cursor_entry()
            .map(|entry| entry.name().to_string_lossy().to_string())
            .as_deref(),
        Some("one.txt")
    );
    shell.dispatch(Command::UnmarkFiles);
    assert_eq!(shell.pane(Side::Left).marked().len(), 0);
    shell.dispatch(Command::MarkFiles);
    shell.dispatch(Command::InvertFiles);
    assert_eq!(
        shell.pane(Side::Left).marked().len(),
        0,
        "инверсия снимает всё"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_and_restore_selection_survives_a_move_away_and_back() {
    // «Сохранить выделение» / «Восстановить выделение»: набор помнится
    // путями, а не номерами строк, поэтому после ухода в подкаталог и
    // возврата отметки встают на те же файлы.
    let dir = work_dir("selection");
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    for name in ["keep.txt", "skip.txt"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "keep.txt");
    shell.press("insert");
    assert_eq!(shell.dispatch(Command::SaveSelection), Outcome::Done);
    assert_eq!(shell.saved_selection().len(), 1);
    shell.dispatch(Command::UnmarkFiles);
    assert_eq!(shell.pane(Side::Left).marked().len(), 0, "отметки сняты");
    assert_eq!(shell.dispatch(Command::RestoreSelection), Outcome::Done);
    let marks: Vec<String> = shell
        .pane(Side::Left)
        .marked()
        .iter()
        .map(|entry| entry.name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        marks,
        vec!["keep.txt".to_string()],
        "вернулась одна отметка"
    );
    // Повторное восстановление при уже стоящей отметке — не «ничего не
    // вернулось»: набор на месте, и это успех.
    assert_eq!(shell.dispatch(Command::RestoreSelection), Outcome::Done);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compare_by_content_names_the_first_different_byte() {
    // «Сравнить по содержимому…»: файл под курсором левой панели против
    // файла под курсором правой. Итог — окно отчёта с номером байта.
    let dir = work_dir("cmp");
    let bytes = vec![9u8; 5000];
    std::fs::write(dir.join("a.bin"), &bytes).expect("файл");
    std::fs::write(dir.join("same.bin"), &bytes).expect("файл");
    let mut broken = bytes.clone();
    broken[4321] = 1;
    std::fs::write(dir.join("b.bin"), &broken).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();

    cursor_to_side(&mut shell, Side::Left, "a.bin");
    cursor_to_side(&mut shell, Side::Right, "same.bin");
    // Оба файла читаются в рабочем потоке (аудит 011, A4): команда принимает задачу,
    // отчёт открывается по её завершении.
    assert!(matches!(
        shell.dispatch(Command::CompareByContent),
        Outcome::Queued(_)
    ));
    shell.wait_jobs(Duration::from_secs(30));
    let body = shell.dialog().expect("окно отчёта").prompt.clone();
    assert!(body.contains("одинаковые"), "{body}");
    shell.dialog_choose(Choice::Ok);

    cursor_to_side(&mut shell, Side::Right, "b.bin");
    assert!(matches!(
        shell.dispatch(Command::CompareByContent),
        Outcome::Queued(_)
    ));
    shell.wait_jobs(Duration::from_secs(30));
    let body = shell.dialog().expect("окно отчёта").prompt.clone();
    assert!(body.contains("4321"), "номер байта в отчёте: {body}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn checksums_are_queued_and_land_in_a_report() {
    // «Посчитать CRC-суммы…» — работа в очереди, а не в потоке окна:
    // `Outcome::Queued`, потом отчёт в окне и в `last_checksums`.
    let dir = work_dir("digest");
    std::fs::write(dir.join("data.bin"), b"123456789").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "data.bin");
    let outcome = shell.dispatch(Command::ChecksumsCount);
    assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let report = shell.last_checksums().expect("отчёт посчитан").clone();
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].checksums.crc32, "CBF43926");
    let body = shell.dialog().expect("окно отчёта").prompt.clone();
    assert!(body.contains("data.bin"), "{body}");
    assert!(body.contains("CBF43926"), "{body}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn properties_on_the_parent_row_describe_the_current_directory() {
    // Курсор после входа в панель стоит на `..`, и «Свойства» отвечали
    // `empty-pane` — то есть отказом на ровном месте: человек ничего не
    // выбирал, он и так стоит в каталоге. TC и Far показывают свойства
    // каталога, где стоишь. Ловил это `scripts/smoke.sh`.
    let dir = work_dir("props-parent");
    std::fs::write(dir.join("one.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let parent_row = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .position(|row| row.kind() == EntryKind::Parent)
        .expect("строка `..` на месте");
    shell.pane_mut(Side::Left).set_cursor(parent_row);
    assert!(
        matches!(shell.dispatch(Command::Properties), Outcome::Question(_)),
        "свойства на `..` — окно, а не отказ"
    );
    let dialog = shell.dialog().expect("окно свойств");
    let title = dialog.title.clone();
    let expected = dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .expect("у временного каталога есть имя");
    assert!(
        title.contains(&expected),
        "в заголовке текущий каталог «{expected}», а не что-то ещё: {title}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn attributes_are_edited_in_the_properties_window() {
    // Контракт изменился в заходе 29: «Атрибуты» открывают **то же** окно, что
    // и «Свойства», — отдельного текстового диалога прав больше нет (`UI.md` §6).
    // Проверяем главное: галочка в этом окне доходит до файла.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = work_dir("attrs");
    let path = dir.join("script.sh");
    std::fs::write(&path, b"#!/bin/sh\n").expect("файл");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("права");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "script.sh");
    assert!(matches!(
        shell.dispatch(Command::Attributes),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("окно свойств");
    assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Properties);
    // Имя строки, которого нет, — узнаваемый отказ, а не тишина.
    assert_eq!(
        shell.dialog_set_date("none", "now"),
        Outcome::Error("no-such-row".to_string())
    );
    cursor_to_row(&mut shell, "o-w");
    assert_eq!(shell.dialog_toggle_row(), Outcome::Done);
    assert!(
        shell.dialog().expect("окно").dirty(),
        "галочка сделала окно грязным"
    );
    assert!(
        matches!(shell.dialog_accept(), Outcome::Question(_)),
        "окно перечиталось, а не закрылось"
    );
    let mode = tn_fs::permissions(&path).expect("права").octal();
    assert_eq!(mode, "646", "бит дошёл до файла: {mode}");
    assert!(
        !shell.dialog().expect("окно свойств").dirty(),
        "после записи окно перечитано"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_date_is_typed_into_the_row_and_reaches_the_file() {
    // Правка даты: текст разбирает оболочка, пишет `tn-fs` (`File::set_times`).
    // Опечатка слышна сразу — `bad-date`, а не «применил как понял».
    let dir = work_dir("props-date");
    let path = dir.join("a.txt");
    std::fs::write(&path, b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "a.txt");
    assert!(matches!(
        shell.dispatch(Command::Properties),
        Outcome::Question(_)
    ));
    assert_eq!(
        shell.dialog_set_date("modified", "2026-02-31"),
        Outcome::Error("bad-date: modified".to_string()),
        "31 февраля — отказ, а не третье марта"
    );
    assert_eq!(
        shell.dialog_set_date("size", "2026-03-04 05:06"),
        Outcome::Error("not-a-date".to_string()),
        "сведение не правится"
    );
    assert_eq!(
        shell.dialog_set_date("created", "2026-03-04 05:06"),
        Outcome::Error("not-a-date".to_string()),
        "«создан» — показ, а не правка"
    );
    assert_eq!(
        shell.dialog_set_date("modified", "2026-03-04 05:06"),
        Outcome::Done
    );
    assert!(shell.dialog().expect("окно").dirty());
    assert!(matches!(shell.dialog_accept(), Outcome::Question(_)));
    let stamp = std::fs::metadata(&path)
        .expect("метаданные")
        .modified()
        .expect("изменён")
        .duration_since(std::time::UNIX_EPOCH)
        .expect("после эпохи")
        .as_secs();
    // Введённое — местное время машины: на диск уходит UTC, то есть местное
    // минус пояс. В поясе теста (UTC или Москва) это одно и то же правило.
    let entered = 1_772_600_760; // 2026-03-04 05:06, прочитанное как UTC
    let offset = offset_for_local(entered);
    assert_eq!(stamp as i64, entered - offset, "дата записана в файл");
    assert_eq!(
        format_time_at(stamp as i64, offset),
        "2026-03-04 05:06",
        "и видна той же"
    );
    assert!(
        !shell.dialog().expect("окно свойств").dirty(),
        "окно перечитано: применять снова нечего"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_date_before_the_epoch_keeps_its_own_date() {
    // Файл из архива с mtime 1985 года не должен выглядеть как «1969-12-31 23:59»:
    // подпись — дата файла, а не заглушка на все времена до эпохи.
    let before = -3600;
    assert_eq!(format_time_at(before, 0), "1969-12-31 23:00", "UTC");
    assert_eq!(
        format_time_at(before, 3 * 3600),
        "1970-01-01 02:00",
        "Москва"
    );
    let old = -15 * 365 * 86_400;
    assert_eq!(
        format_time_at(old, 0),
        "1955-01-05 00:00",
        "15 лет до эпохи, с високосными"
    );
    assert_eq!(
        parse_time_with("1955-01-05 00:00", 0).map(secs_of),
        Some(old)
    );
    assert_eq!(
        parse_time_with("1969-12-31 23:00", 0).map(secs_of),
        Some(before)
    );
}

#[test]
fn an_oversized_part_size_is_refused_instead_of_overflowing() {
    // `99999999999G` — уже не размер: умножение на 1024³ не помещается в `u64`.
    assert_eq!(parse_size("99999999999G"), None);
    assert_eq!(parse_size(&format!("{}K", u64::MAX / 512)), None);
    assert_eq!(
        parse_size("700K"),
        Some(700 * 1024),
        "обычный размер разбирается"
    );
    assert_eq!(parse_size("0"), None, "нулевая часть — не размер");
}

#[test]
fn target_equals_source_and_open_in_side_name_the_same_folder() {
    // «Получатель = Источнику» и `Ctrl+←`/`Ctrl+→`: обе команды ведут панель
    // в каталог, который виден на другой. Проверяется путь, а не факт вызова.
    let left = work_dir("target-left");
    let right = work_dir("target-right");
    std::fs::create_dir_all(left.join("inner")).expect("подкаталог");
    std::fs::write(left.join("file.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&left).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Right, &right);
    shell.settle_scans();

    assert_eq!(shell.dispatch(Command::TargetEqualsSource), Outcome::Done);
    assert_eq!(shell.pane(Side::Right).location(), left.as_path());

    // Курсор на подкаталоге `inner`: `Ctrl+→` открывает его справа.
    cursor_to(&mut shell, "inner");
    assert_eq!(shell.dispatch(Command::OpenInRight), Outcome::Done);
    assert_eq!(shell.pane(Side::Right).location(), left.join("inner"));
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn a_folder_opens_in_a_new_tab_on_the_chosen_side() {
    // `Ctrl+↑` / `Ctrl+Shift+↑`: папка под курсором — новой вкладкой. Левая
    // панель получает вкладку у себя, правая — у себя, и обе показывают
    // ровно тот каталог, на котором стоял курсор.
    let dir = work_dir("tab-here");
    std::fs::create_dir_all(dir.join("inner")).expect("подкаталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "inner");

    assert_eq!(shell.dispatch(Command::OpenTabHere), Outcome::Done);
    shell.settle_scans();
    assert_eq!(shell.tabs_count(Side::Left), 2, "вкладка появилась");
    assert_eq!(shell.pane(Side::Left).location(), dir.join("inner"));

    assert_eq!(shell.dispatch(Command::OpenTabHereOther), Outcome::Done);
    shell.settle_scans();
    assert_eq!(shell.tabs_count(Side::Right), 2, "вкладка на другой панели");
    assert_eq!(shell.pane(Side::Right).location(), dir.join("inner"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_locked_tab_does_not_move_and_a_partial_one_does_not_close() {
    // Блокировка вкладки — запрет переходов, частичная — запрет закрытия.
    let dir = work_dir("lock");
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    shell.dispatch(Command::NewTab);
    assert_eq!(shell.tabs_count(Side::Left), 2, "вторая вкладка есть");

    assert_eq!(shell.dispatch(Command::LockTab), Outcome::Done);
    assert_eq!(
        shell.navigate(Side::Left, &dir.join("sub")),
        Outcome::Error("locked-tab".to_string())
    );
    assert_eq!(
        shell.dispatch(Command::LockTab),
        Outcome::Done,
        "сняли замок"
    );
    assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);

    assert_eq!(shell.dispatch(Command::PartialLockTab), Outcome::Done);
    assert_eq!(
        shell.dispatch(Command::CloseTab),
        Outcome::Error("last-tab".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_branch_of_the_selection_shows_only_the_chosen_folders() {
    // «Показать все файлы без подкаталогов (в выделенном)»: в панель попадают
    // файлы отмеченных каталогов — и ничего сверх этого.
    let dir = work_dir("branch-selected");
    std::fs::create_dir_all(dir.join("keep")).expect("каталог");
    std::fs::create_dir_all(dir.join("skip")).expect("каталог");
    std::fs::write(dir.join("keep/inner.txt"), b"x").expect("файл");
    std::fs::write(dir.join("skip/other.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(
        shell.dispatch(Command::BranchSelected),
        Outcome::Error("nothing-marked".to_string()),
        "без отметок ветки нет"
    );
    cursor_to(&mut shell, "keep");
    shell.press("insert");
    assert_eq!(shell.dispatch(Command::BranchSelected), Outcome::Done);
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(
        names.iter().any(|name| name.contains("inner.txt")),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|name| name.contains("other.txt")),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn counting_every_folder_queues_one_job_per_folder() {
    // «Подсчитать размеры всех подкаталогов»: задачи в очереди, а не в потоке окна.
    let dir = work_dir("sizes-all");
    for name in ["one", "two"] {
        std::fs::create_dir_all(dir.join(name)).expect("каталог");
        std::fs::write(dir.join(name).join("f.bin"), vec![0u8; 64]).expect("файл");
    }
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let outcome = shell.dispatch(Command::DirSizesAll);
    assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        shell.measured_size(&dir.join("one")).is_some(),
        "размер каталога посчитан"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn low_disk_space_warns_before_copy_and_respects_cancel_or_yes() {
    let dir = work_dir("low-space-copy");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("левый");
    std::fs::create_dir_all(&right).expect("правый");
    std::fs::write(left.join("big.bin"), vec![7u8; 4096]).expect("источник");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // На целевом томе свободно только 512 байт при размере файла 4096 байт.
    shell.set_free_space_probe(std::sync::Arc::new(|_| Some(512)));
    let _ = shell.mark_mask("*.bin");

    // 1. Первая попытка копирования встаёт на предупреждении, не создав файл и `.tn-part-*`.
    assert!(matches!(shell.dispatch(Command::Copy), Outcome::Queued(_)));
    let paused = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(
        paused,
        Outcome::Question("Мало места на диске".to_string()),
        "{paused:?}"
    );
    assert!(
        !right.join("big.bin").exists(),
        "до ответа человека ничего не копируется"
    );
    let entries: Vec<_> = std::fs::read_dir(&right).expect("чтение").collect();
    assert!(entries.is_empty(), "никаких .tn-part не создано: {entries:?}");

    // По умолчанию выбрана «Отмена»: слепой Enter отменяет операцию, а не забивает диск.
    assert_eq!(
        shell.dialog().and_then(Dialog::selected_choice),
        Some(Choice::Cancel)
    );
    assert_eq!(shell.press("enter"), Outcome::Done);
    assert!(shell.dialog().is_none());
    assert!(!right.join("big.bin").exists());
    assert_eq!(shell.open_jobs(), 0, "висящей задачи не осталось");

    // 2. Вторая попытка + явное «Да» (`Choice::Yes`) принудительно завершает копию.
    assert!(matches!(shell.dispatch(Command::Copy), Outcome::Queued(_)));
    let paused = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(paused, Outcome::Question("Мало места на диске".to_string()));
    let resumed = shell.dialog_choose(Choice::Yes);
    assert!(matches!(resumed, Outcome::Queued(_)), "{resumed:?}");
    let done = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(done, Outcome::Done, "{done:?}");
    assert_eq!(
        std::fs::metadata(right.join("big.bin")).expect("скопирован").len(),
        4096
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn same_volume_move_does_not_warn_when_free_space_is_low() {
    let dir = work_dir("low-space-same-vol-move");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("левый");
    std::fs::create_dir_all(&right).expect("правый");
    std::fs::write(left.join("big.bin"), vec![3u8; 4096]).expect("источник");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Даже при 64 байтах свободного места перенос внутри одного тома не требует новых блоков.
    shell.set_free_space_probe(std::sync::Arc::new(|_| Some(64)));
    let _ = shell.mark_mask("*.bin");

    assert!(matches!(shell.dispatch(Command::Move), Outcome::Queued(_)));
    let done = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(done, Outcome::Done, "перенос внутри тома не должен спрашивать: {done:?}");
    assert!(shell.dialog().is_none());
    assert!(right.join("big.bin").exists());
    assert!(!left.join("big.bin").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Отмена после `limit` опубликованных файлов — так же, как её ставит очередь.
struct CancelAfter {
    files: std::sync::atomic::AtomicUsize,
    limit: usize,
}
impl tn_fs::ops::Control for CancelAfter {
    fn is_cancelled(&self) -> bool {
        self.files.load(std::sync::atomic::Ordering::Relaxed) >= self.limit
    }
    fn add_file(&self) {
        self.files.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn an_interrupted_copy_of_a_directory_is_undone_as_a_whole() {
    // Прерванное копирование каталога оставляет в назначении кусок дерева. Он создан нами
    // целиком, поэтому отмена убирает его — но только если отчёт о нём знает: раньше
    // `created` пополнялся лишь после успеха, и кусок оставался навсегда.
    let dir = work_dir("undo-interrupted");
    let source = dir.join("tree");
    std::fs::create_dir_all(&source).expect("источник");
    for name in ["a", "b", "c", "d"] {
        std::fs::write(source.join(name), b"bytes").expect("файл");
    }
    let destination = dir.join("out");
    std::fs::create_dir_all(&destination).expect("назначение");
    let target = destination.join("tree");

    let control = CancelAfter {
        files: std::sync::atomic::AtomicUsize::new(0),
        limit: 2,
    };
    let report = tn_fs::ops::copy(
        std::slice::from_ref(&source),
        &destination,
        tn_fs::ops::ConflictPolicy::Ask,
        &control,
    )
    .expect("отчёт");
    assert!(report.canceled);
    assert_eq!(report.created, vec![target.clone()], "созданное названо");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.remember_undo("copy", &report, false);
    assert_eq!(shell.undo_steps(), 1, "прерванная копия отменяема");

    shell.undo();
    shell.wait_jobs(Duration::from_secs(5));
    assert!(!target.exists(), "кусок дерева убран целиком");
}
