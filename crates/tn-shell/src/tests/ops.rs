//! Операции, свойства, атрибуты, даты, части, сравнение, контрольные суммы.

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
fn the_hint_line_names_the_marks() {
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

    // Создание каталога сводку не меняет: обещать отмену больше нечем.
    let outcome = shell.create_dir_here("made");
    assert_eq!(outcome, Outcome::Done);
    assert!(dir.join("made").is_dir(), "каталог создан");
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
    // Уход в подкаталог и обратно — по-настоящему: панель уходит со своего
    // каталога, и восстановление обязано найти файлы по сохранённым путям,
    // а не по строкам, которые в подкаталоге вообще другие.
    assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);
    shell.settle_scans();
    assert_eq!(
        shell.pane(Side::Left).location(),
        dir.join("sub").as_path(),
        "панель в подкаталоге"
    );
    assert_eq!(shell.navigate(Side::Left, &dir), Outcome::Done);
    shell.settle_scans();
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
    // каталога, где стоишь. Случай охраняет этот тест.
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
    // «Атрибуты» открывают **то же** окно, что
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
    let mode = tn_fs::permissions(&path).expect("права").mode & 0o777;
    assert_eq!(mode, 0o646, "бит дошёл до файла: {mode:o}");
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
    assert!(matches!(
        shell.dispatch(Command::BranchSelected),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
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
fn a_branch_scan_does_not_replace_a_panel_after_navigation() {
    let dir = work_dir("branch-stale");
    std::fs::create_dir_all(dir.join("keep")).expect("каталог");
    std::fs::create_dir_all(dir.join("elsewhere")).expect("каталог");
    std::fs::write(dir.join("keep/inner.txt"), b"x").expect("файл");
    std::fs::write(dir.join("elsewhere/current.txt"), b"y").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "keep");
    shell.press("insert");
    assert!(matches!(
        shell.dispatch(Command::BranchSelected),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.navigate(Side::Left, &dir.join("elsewhere")),
        Outcome::Done
    );
    shell.wait_jobs(std::time::Duration::from_secs(30));

    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(
        names.iter().any(|name| name.contains("current.txt")),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|name| name.contains("inner.txt")),
        "{names:?}"
    );
    assert!(
        !shell.branch_selected(),
        "устаревший результат не оставляет режим ветки включённым"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renaming_a_directory_reports_it_as_a_directory_not_a_file() {
    let dir = work_dir("rename-directory-count");
    std::fs::create_dir_all(dir.join("folder/child")).expect("каталоги");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "folder");

    assert_eq!(shell.rename_cursor("renamed"), Outcome::Done);
    let report = &shell.last_op().expect("итог переименования").report;
    assert_eq!(report.files, 0);
    assert_eq!(report.dirs, 1);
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
fn a_cancelled_size_job_leaves_no_number_at_all() {
    // Отмена счёта — не «ноль файлов»: ноль читался бы как «каталог пуст».
    // Тест жмёт отмену на уже поставленной задаче и проверяет, что числа не появилось.
    let dir = work_dir("size-cancelled");
    std::fs::create_dir_all(dir.join("folder")).expect("каталог");
    std::fs::write(dir.join("folder/f.bin"), vec![0u8; 64]).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "folder");

    // Пауза удерживает задание в очереди: отмена ниже детерминированно происходит до старта,
    // а не соревнуется с быстрым worker на маленьком временном каталоге.
    shell.pause_jobs();
    let outcome = shell.dispatch(Command::DirSize);
    let Outcome::Queued(id) = outcome else {
        panic!("счёт ставится в очередь: {outcome:?}");
    };
    // Отменяем до того, как рабочий поток дошёл до счёта; порядок «отмена раньше старта»
    // и есть тот случай, который раньше давал молчаливый ноль файлов.
    let _ = shell.jobs.cancel(id);
    shell.wait_jobs(std::time::Duration::from_secs(30));

    let path = dir.join("folder");
    assert_eq!(
        shell.measured_size(&path),
        None,
        "у отменённого счёта нет числа: ни правды, ни нуля"
    );
    assert_eq!(
        shell.measured_complete(&path),
        None,
        "и «полон ли он» тоже нет — итога не было"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_full_size_job_says_its_number_is_the_whole_truth() {
    // Обратная сторона: без отмены счёт честный, и `measured_complete` это подтверждает.
    let dir = work_dir("size-complete");
    std::fs::create_dir_all(dir.join("folder")).expect("каталог");
    std::fs::write(dir.join("folder/f.bin"), vec![0u8; 64]).expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    cursor_to(&mut shell, "folder");

    let _ = shell.dispatch(Command::DirSize);
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let path = dir.join("folder");
    assert_eq!(shell.measured_size(&path), Some(64));
    assert_eq!(
        shell.measured_complete(&path),
        Some(true),
        "ничего не оборвалось — число целое"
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
    assert!(matches!(
        shell.copy_selection(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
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
    assert!(
        entries.is_empty(),
        "никаких .tn-part не создано: {entries:?}"
    );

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
    assert!(matches!(
        shell.copy_selection(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    let paused = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(paused, Outcome::Question("Мало места на диске".to_string()));
    let resumed = shell.dialog_choose(Choice::Yes);
    assert!(matches!(resumed, Outcome::Queued(_)), "{resumed:?}");
    let done = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(done, Outcome::Done, "{done:?}");
    assert_eq!(
        std::fs::metadata(right.join("big.bin"))
            .expect("скопирован")
            .len(),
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

    assert!(matches!(
        shell.move_selection(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    let done = shell.wait_jobs(std::time::Duration::from_secs(10));
    assert_eq!(
        done,
        Outcome::Done,
        "перенос внутри тома не должен спрашивать: {done:?}"
    );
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
        self.files
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn an_interrupted_copy_of_a_directory_names_what_it_created() {
    // Прерванное копирование каталога оставляет в назначении кусок дерева. Он создан нами
    // целиком, и отчёт обязан его назвать: раньше `created` пополнялся лишь после успеха,
    // и кусок оставался безымянным — а безымянное не убрать ни отменой, ни человеком.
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
    assert!(target.exists(), "кусок дерева на диске");
}

#[test]
fn a_failed_first_step_does_not_send_the_rest_of_the_operation() {
    // Ответ на конфликт ставил **две** независимые задачи — первый элемент и
    // весь остаток. Отказ первого («назначение изменилось после подтверждения») не мешал остатку
    // разложить файлы, и человек видел «частично» там, где не сделано ничего.
    let dir = work_dir("rest-after-failure");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    std::fs::write(left.join("a.txt"), b"first").expect("первый");
    std::fs::write(left.join("b.txt"), b"second").expect("второй");
    // Конфликт по первому имени: в назначении уже лежит другое.
    std::fs::write(right.join("a.txt"), b"there was something here").expect("конфликт");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.dispatch(Command::MarkFiles), Outcome::Done);
    let outcome = shell.move_selection(tn_fs::ops::ConflictPolicy::Ask);
    assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
    // Ждём вопроса о конфликте, не отвечая.
    let question = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(matches!(question, Outcome::Question(_)), "{question:?}");
    // Ответ получен, но работа ещё стоит: подменяем **источник** первого шага — сверка выбора
    // обязана отказать, а остаток после отказа ехать не должен.
    shell.pause_jobs();
    assert!(matches!(
        shell.dialog_choose(Choice::Overwrite),
        Outcome::Queued(_) | Outcome::Done
    ));
    std::fs::write(left.join("a.txt"), b"someone else wrote this").expect("подмена источника");
    shell.resume_jobs();
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));

    assert_eq!(
        std::fs::read(right.join("a.txt")).expect("чужой файл в назначении цел"),
        b"there was something here",
        "отказ первого шага не тронул назначение"
    );
    assert!(
        !right.join("b.txt").exists(),
        "остаток не поехал после отказа первого шага"
    );
    assert!(left.join("b.txt").exists(), "второй файл остался на месте");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_rest_of_a_move_carries_the_snapshots_of_the_selection() {
    // Остаток после конфликта нёс только пути. Если второй файл подменили,
    // пока человек отвечал на вопрос, перенос уносил бы уже другой файл.
    let dir = work_dir("rest-snapshots");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    std::fs::write(left.join("a.txt"), b"first").expect("первый");
    std::fs::write(left.join("b.txt"), b"second").expect("второй");
    std::fs::write(right.join("a.txt"), b"there was something here").expect("конфликт");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.dispatch(Command::MarkFiles), Outcome::Done);
    assert!(matches!(
        shell.move_selection(tn_fs::ops::ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Question(_)
    ));
    shell.pause_jobs();
    assert!(matches!(
        shell.dialog_choose(Choice::Overwrite),
        Outcome::Queued(_) | Outcome::Done
    ));
    // Второй файл подменили, пока человек отвечал.
    std::fs::write(left.join("b.txt"), b"someone else entirely").expect("подмена второго");
    shell.resume_jobs();
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));

    assert!(
        !right.join("b.txt").exists(),
        "подменённый второй файл не перенесён"
    );
    assert_eq!(
        std::fs::read(left.join("b.txt")).expect("подменённый цел"),
        b"someone else entirely"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_question_waits_its_turn_instead_of_evicting_the_first() {
    // `pending_op` — один слот, а `dialog_open` заменял открытый вопрос.
    // Две задачи доходили до конфликтов, и второй вопрос съедал первый вместе с его ответом.
    let dir = work_dir("two-questions");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(left.join("one")).expect("первый источник");
    std::fs::create_dir_all(left.join("two")).expect("второй источник");
    std::fs::create_dir_all(&right).expect("назначение");
    std::fs::write(left.join("one/a.txt"), b"first").expect("файл");
    std::fs::write(left.join("two/b.txt"), b"second").expect("файл");
    // Оба имени заняты в назначении: два конфликта, две задачи.
    std::fs::write(right.join("a.txt"), b"occupied a").expect("конфликт");
    std::fs::write(right.join("b.txt"), b"occupied b").expect("конфликт");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.pause_jobs();
    assert!(matches!(
        shell.transfer(
            "move",
            &[left.join("one/a.txt")],
            &right,
            tn_fs::ops::ConflictPolicy::Ask,
            true
        ),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.transfer(
            "move",
            &[left.join("two/b.txt")],
            &right,
            tn_fs::ops::ConflictPolicy::Ask,
            true
        ),
        Outcome::Queued(_)
    ));
    shell.resume_jobs();

    // Первый вопрос о `a.txt`.
    let first = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        matches!(first, Outcome::Question(_)),
        "ожидали вопрос, получили {first:?}"
    );
    // Вопрос называет назначение: «Заменить «…/a.txt»?».
    assert!(
        shell.dialog().is_some_and(|dialog| {
            dialog.prompt.contains("a.txt")
                || dialog
                    .context
                    .as_deref()
                    .is_some_and(|path| path.contains("a.txt"))
        }),
        "первый вопрос про a.txt: {:?}",
        shell
            .dialog()
            .map(|dialog| (dialog.prompt.clone(), dialog.context.clone()))
    );
    // Вторая задача успевает закончиться и хочет свой вопрос: `wait_jobs` выходит на открытом
    // диалоге, поэтому доводим очередь до конца сами — итог обязан **встать в очередь**, а не
    // заменить открытый вопрос.
    let start = std::time::Instant::now();
    while shell.held_results.is_empty() && start.elapsed() < std::time::Duration::from_secs(30) {
        let _ = shell.drain_jobs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        !shell.held_results.is_empty(),
        "второй итог ждёт очереди, а не пропал"
    );
    assert!(
        shell.dialog().is_some_and(|dialog| {
            dialog.prompt.contains("a.txt")
                || dialog
                    .context
                    .as_deref()
                    .is_some_and(|path| path.contains("a.txt"))
        }),
        "первый вопрос не подменён вторым: {:?}",
        shell
            .dialog()
            .map(|dialog| (dialog.prompt.clone(), dialog.context.clone()))
    );

    // Ответ на первый показывает второй — а не теряет его.
    let second = shell.dialog_choose(Choice::Skip);
    assert!(
        matches!(second, Outcome::Question(_)),
        "ожидали второй вопрос, получили {second:?}"
    );
    assert!(
        shell.dialog().is_some_and(|dialog| {
            dialog.prompt.contains("b.txt")
                || dialog
                    .context
                    .as_deref()
                    .is_some_and(|path| path.contains("b.txt"))
        }),
        "второй вопрос про свой файл: {:?}",
        shell
            .dialog()
            .map(|dialog| (dialog.prompt.clone(), dialog.context.clone()))
    );
    assert!(
        left.join("one/a.txt").exists(),
        "первый файл остался (пропущен)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overwriting_after_a_conflict_checks_the_destination_for_copy_and_move() {
    for (moving, choice, replace) in [
        (false, Choice::Overwrite, true),
        (true, Choice::Overwrite, true),
        (false, Choice::OverwriteAll, true),
        (true, Choice::OverwriteAll, true),
        (false, Choice::Overwrite, false),
        (true, Choice::Overwrite, false),
    ] {
        let dir = work_dir(if moving {
            "conflict-seen-move"
        } else {
            "conflict-seen-copy"
        });
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).expect("источник");
        std::fs::create_dir_all(&right).expect("назначение");
        let source = left.join("a.txt");
        let target = right.join("a.txt");
        std::fs::write(&source, b"source").expect("источник");
        std::fs::write(&target, b"old target").expect("назначение");
        let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(
            shell.transfer(
                "test-transfer",
                &[source.clone()],
                &right,
                tn_fs::ops::ConflictPolicy::Ask,
                moving
            ),
            Outcome::Queued(_)
        ));
        assert!(matches!(
            shell.wait_jobs(std::time::Duration::from_secs(30)),
            Outcome::Question(_)
        ));
        shell.pause_jobs();
        std::fs::rename(&target, right.join("old-target")).expect("прежняя запись");
        if replace {
            std::fs::write(&target, b"new target").expect("подмена назначения");
        }
        assert!(matches!(shell.dialog_choose(choice), Outcome::Queued(_)));
        shell.resume_jobs();
        let result = shell.wait_jobs(std::time::Duration::from_secs(30));
        if replace {
            assert!(
                matches!(result, Outcome::Error(_)),
                "подмена должна быть отклонена: {result:?}"
            );
            assert_eq!(std::fs::read(&target).expect("назначение"), b"new target");
            assert_eq!(std::fs::read(&source).expect("источник"), b"source");
        } else {
            // Исчезнувшее назначение — свободное имя, а не согласие заменить новый объект.
            assert_eq!(
                std::fs::read(&target).expect("новая копия или перенесённый файл"),
                b"source"
            );
            if !moving {
                assert_eq!(result, Outcome::Done);
                assert_eq!(std::fs::read(&source).expect("источник копии"), b"source");
            } else if source.exists() {
                assert!(
                    matches!(result, Outcome::Error(ref text) if text.contains("источник не удалён")),
                    "копирующий перенос: {result:?}"
                );
                assert_eq!(std::fs::read(&source).unwrap(), b"source");
            } else {
                assert_eq!(result, Outcome::Done, "атомарный перенос: {result:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn overwrite_all_still_checks_confirmed_sources() {
    let dir = work_dir("overwrite-all-sources");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    let first = left.join("a.txt");
    let second = left.join("b.txt");
    std::fs::write(&first, b"first").expect("файл");
    std::fs::write(&second, b"second").expect("файл");
    std::fs::write(right.join("a.txt"), b"occupied").expect("конфликт");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert!(matches!(
        shell.transfer(
            "move",
            &[first.clone(), second.clone()],
            &right,
            tn_fs::ops::ConflictPolicy::Ask,
            true
        ),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Question(_)
    ));
    shell.pause_jobs();
    std::fs::rename(&second, left.join("old-second")).expect("прежний источник");
    std::fs::write(&second, b"new second").expect("подмена источника");
    assert!(matches!(
        shell.dialog_choose(Choice::OverwriteAll),
        Outcome::Queued(_)
    ));
    shell.resume_jobs();
    let result = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        matches!(result, Outcome::Error(_)),
        "должен быть отказ: {result:?}"
    );
    assert_eq!(
        std::fs::read(&second).expect("подменённый источник"),
        b"new second"
    );
    assert!(
        !right.join("b.txt").exists(),
        "подменённый файл не перенесён"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_search_result_waits_for_an_existing_conflict_question() {
    let dir = work_dir("search-after-conflict");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    let source = left.join("a.txt");
    std::fs::write(&source, b"source").expect("файл");
    std::fs::write(right.join("a.txt"), b"occupied").expect("конфликт");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.pause_jobs();
    assert!(matches!(
        shell.transfer(
            "copy",
            &[source.clone()],
            &right,
            tn_fs::ops::ConflictPolicy::Ask,
            false
        ),
        Outcome::Queued(_)
    ));
    assert_eq!(shell.search_start("*.txt", "", false), Outcome::Done);
    shell.resume_jobs();

    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Question(_)
    ));
    let start = std::time::Instant::now();
    while shell.held_results.is_empty() && start.elapsed() < std::time::Duration::from_secs(30) {
        let _ = shell.drain_jobs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        !shell.held_results.is_empty(),
        "поиск ждёт ответа на конфликт"
    );
    assert!(
        shell
            .dialog()
            .is_some_and(|dialog| matches!(&dialog.kind, DialogKind::Conflict))
    );
    assert!(matches!(
        shell.dialog_choose(Choice::Skip),
        Outcome::Question(_)
    ));
    assert!(
        shell
            .dialog()
            .is_some_and(|dialog| matches!(&dialog.kind, DialogKind::Pick))
    );
    assert!(source.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_conflict_question_rises_above_an_open_tool_form_instead_of_waiting_for_it() {
    let dir = work_dir("conflict-over-tool");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    let source = left.join("a.txt");
    std::fs::write(&source, b"source").expect("файл");
    std::fs::write(right.join("a.txt"), b"occupied").expect("конфликт");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.pause_jobs();
    // Форма нового каталога — инструмент (окно ОС), а не модальный вопрос:
    // итог задачи обязан встать поверх неё, а не ждать её закрытия.
    assert!(matches!(
        shell.dispatch(Command::CreateDir),
        Outcome::Question(_)
    ));
    assert!(
        shell.dialog().is_some_and(|dialog| dialog.is_tool_window()),
        "форма каталога — инструмент: {:?}",
        shell.dialog().map(|dialog| dialog.prompt.clone())
    );
    assert!(matches!(
        shell.transfer(
            "copy",
            &[source.clone()],
            &right,
            tn_fs::ops::ConflictPolicy::Ask,
            false
        ),
        Outcome::Queued(_)
    ));
    shell.resume_jobs();

    // `wait_jobs` не годится: он выходит, едва увидев открытый диалог, а форма
    // инструмента открыта с самого начала. Доводим очередь сами до вопроса.
    let start = std::time::Instant::now();
    while !shell
        .dialog()
        .is_some_and(|dialog| matches!(dialog.kind, DialogKind::Conflict))
        && start.elapsed() < std::time::Duration::from_secs(30)
    {
        let _ = shell.drain_jobs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        shell.held_results.is_empty(),
        "итог не ждёт закрытия инструмента — вопрос встал поверх него"
    );
    assert!(
        shell
            .dialog()
            .is_some_and(|dialog| matches!(&dialog.kind, DialogKind::Conflict)),
        "поверх формы — вопрос о конфликте: {:?}",
        shell.dialog().map(|dialog| dialog.prompt.clone())
    );
    assert_eq!(shell.dialogs.len(), 2, "форма и вопрос живут слотами");

    // Ответ на конфликт возвращает к форме инструмента — она не потеряна.
    let _ = shell.dialog_choose(Choice::Skip);
    assert!(
        shell.dialog().is_some_and(|dialog| dialog.is_tool_window()),
        "после ответа снова форма инструмента"
    );
    let _ = shell.dialog_cancel();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn mass_rename_applies_the_rule_to_the_bytes_of_a_name_that_is_not_utf8() {
    // правило «добавить префикс» раньше пересобирало имя из строки, где не-UTF-8 байт уже
    // заменён на `U+FFFD`: содержимое оставалось, имя — нет. Теперь правило применяется к байтам.
    use std::os::unix::ffi::OsStrExt;
    let dir = work_dir("mass-rename-bytes-rule");
    let bad = dir.join(std::ffi::OsStr::from_bytes(b"caf\xE9.txt"));
    std::fs::write(&bad, b"content").expect("файл с не-UTF-8 именем");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.dispatch(Command::MarkFiles), Outcome::Done);
    let opened = shell.open_mass_rename();
    assert!(matches!(opened, Outcome::Question(_)), "{opened:?}");
    let fields = [
        "new-".to_string(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    ];
    let input = match &mut shell.dialogs.last_mut().expect("форма").pending {
        PendingAction::MassRename(input) => input.take(),
        _ => None,
    };
    let applied = shell.apply_mass_rename(&fields, input);
    assert!(matches!(applied, Outcome::Done), "{applied:?}");

    let names: Vec<Vec<u8>> = std::fs::read_dir(&dir)
        .expect("каталог")
        .flatten()
        .map(|entry| entry.file_name().as_bytes().to_vec())
        .collect();
    assert!(
        names.contains(&b"new-caf\xE9.txt".to_vec()),
        "байт имени сохранён, добавлен только префикс: {names:?}"
    );
    assert!(
        !names.contains(&b"caf\xE9.txt".to_vec()),
        "прежнего имени нет: {names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|name| name.windows(3).any(|w| w == b"\xEF\xBF\xBD")),
        "ни одного заменителя U+FFFD в именах: {names:?}"
    );
    assert_eq!(
        std::fs::read(dir.join(std::ffi::OsStr::from_bytes(b"new-caf\xE9.txt"))).expect("файл"),
        b"content"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn continuing_after_the_low_space_question_checks_the_selected_element() {
    // Последний предел из `FS-SAFETY` §3: продолжение после вопроса о месте шло по путям. Пока
    // человек отвечал, по пути источника мог оказаться другой файл — и копия делалась бы не с того.
    let dir = work_dir("low-space-confirmed");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("левый");
    std::fs::create_dir_all(&right).expect("правый");
    std::fs::write(left.join("big.bin"), vec![7u8; 4096]).expect("источник");

    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    shell.set_free_space_probe(std::sync::Arc::new(|_| Some(512)));
    assert_eq!(shell.dispatch(Command::MarkFiles), Outcome::Done);
    assert!(matches!(
        shell.copy_selection(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Question("Мало места на диске".to_string())
    );

    // Ответ «Да» ещё не начал работу: подменяем источник **другой записью** — новый файл занимает
    // то же имя. Так подмена видна по одной личности (`dev`+`ino`) и не зависит от разрешения
    // часов файловой системы: перезапись того же файла тем же размером на грубых часах выглядела бы
    // «тем же элементом», и тест краснел бы через раз — а правило говорит про **элемент**, не про
    // Байты.
    shell.pause_jobs();
    assert!(matches!(
        shell.dialog_choose(Choice::Yes),
        Outcome::Queued(_)
    ));
    let fresh = left.join("big.bin.new");
    std::fs::write(&fresh, vec![9u8; 4096]).expect("новая запись");
    std::fs::rename(&fresh, left.join("big.bin")).expect("подмена источника");
    shell.resume_jobs();
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));

    assert!(
        !right.join("big.bin").exists(),
        "подменённый источник не скопирован"
    );
    assert_eq!(
        std::fs::read(left.join("big.bin")).expect("подменённый цел"),
        vec![9u8; 4096]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn mass_rename_detects_case_sensitivity_of_the_directory() {
    // Preview берёт чувствительность из API каталога, а не из `cfg!(windows)`: на обычном
    // Linux-томе ответ Sensitive — предупреждения нет; где API молчит (Unknown),
    // предупреждение обязано остаться, а не выдаваться за подтверждённое правило.
    let dir = work_dir("mass-rename-case");
    std::fs::write(dir.join("Readme.txt"), b"neighbour").expect("сосед");
    std::fs::write(dir.join("notes.txt"), b"mine").expect("свой");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    // Отмечаем именно `notes.txt`: курсор ставим по пути, а не «первую строку».
    let target = std::fs::canonicalize(dir.join("notes.txt")).expect("путь");
    shell.pane_mut(Side::Left).set_cursor_to_path(&target);
    assert_eq!(shell.dispatch(Command::MarkFiles), Outcome::Done);
    assert!(matches!(shell.open_mass_rename(), Outcome::Question(_)));
    let detected = tn_fs::massrename::case_sensitivity_of(&dir);
    let prompt = shell
        .dialog()
        .expect("диалог переименования")
        .prompt
        .clone();
    if detected == tn_fs::massrename::CaseSensitivity::Unknown {
        assert!(
            prompt.contains("Регистр тома неизвестен"),
            "нет ответа API — preview предупреждает: {prompt}"
        );
    } else {
        assert!(
            !prompt.contains("Регистр тома неизвестен"),
            "API ответил ({detected:?}) — предупреждения нет: {prompt}"
        );
    }
    let fields = [
        String::new(),
        String::new(),
        "notes".to_string(),
        "README".to_string(),
        String::new(),
    ];
    let input = match &mut shell.dialogs.last_mut().expect("форма").pending {
        PendingAction::MassRename(input) => input.take(),
        _ => None,
    };
    let applied = shell.apply_mass_rename(&fields, input);
    assert!(matches!(applied, Outcome::Done), "{applied:?}");

    assert!(
        dir.join("README.txt").exists(),
        "новое имя заняло своё место"
    );
    assert!(
        dir.join("Readme.txt").exists(),
        "сосед с другим регистром цел"
    );
    assert!(!dir.join("notes.txt").exists(), "прежнее имя сменилось");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_checksum_list_with_a_bad_line_does_not_report_a_complete_check() {
    // прежде мусорная строка `.sfv` выбрасывалась молча, и отчёт «итого: 1 файл,
    // расхождений 0» читался как полная проверка списка.
    let dir = work_dir("sfv-skip");
    std::fs::write(dir.join("file.bin"), b"123456789").expect("файл");
    let list = dir.join("list.sfv");
    std::fs::write(
        &list,
        "CBF43926 file.bin\nэто не строка списка, тут нет суммы\n",
    )
    .expect("список");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    // Курсор — на файл списка: команда берёт `.sfv` под курсором.
    // Путь строки панели — тот же, что просканирован; `canonicalize` на Windows даёт `\\?\`
    // и не совпал бы с путём строки.
    shell.pane_mut(Side::Left).set_cursor_to_path(&list);
    let outcome = shell.checksums_verify();
    assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let body = shell
        .dialog()
        .map(|dialog| dialog.prompt.clone())
        .expect("отчёт открыт диалогом");
    assert!(
        body.contains("строки не разобраны: 1"),
        "отчёт называет неразобранную строку: {body}"
    );
    assert!(
        body.contains("проверка неполная"),
        "и не выдаёт себя за полную: {body}"
    );
    assert!(
        body.contains("строка 2"),
        "с номером строки, чтобы её нашли: {body}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// Проверка копии после записи

#[test]
fn the_verify_option_is_a_setting_of_the_transfer_not_a_fact_about_it() {
    // Опция живёт в оболочке и едет в задачу при постановке: уже идущая копия не меняет правила
    // на ходу, а `state.transfer.verify` говорит, с чем уйдут следующие.
    let left = work_dir("verify-option-left");
    let right = work_dir("verify-option-right");
    std::fs::write(left.join("a.txt"), b"aaa").expect("файл");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.verify_mode(), tn_fs::ops::VerifyMode::Off);
    assert!(
        shell
            .state_json()
            .contains("\"transfer\":{\"verify\":\"off\"}")
    );

    assert_eq!(shell.set_verify("crc32"), Outcome::Done);
    assert_eq!(shell.verify_mode(), tn_fs::ops::VerifyMode::SizeCrc32);
    assert!(
        shell
            .state_json()
            .contains("\"transfer\":{\"verify\":\"size-crc32\"}")
    );
    assert_eq!(
        shell.jobs.verify(),
        shell.verify_mode(),
        "очередь знает то же"
    );

    // Неизвестное имя — отказ, а не «понял как смог»: настройка, которую нельзя проверить,
    // молча оставила бы человека без проверки.
    assert_eq!(
        shell.set_verify("md5"),
        Outcome::Error("unknown-verify: md5".to_string())
    );
    assert_eq!(shell.verify_mode(), tn_fs::ops::VerifyMode::SizeCrc32);

    assert_eq!(shell.set_verify("off"), Outcome::Done);

    // тот же режим двигается из окна — клавишей, без имени режима. Дорога одна:
    // `cycle_verify` идёт через `set_verify`, поэтому оболочка и очередь узнают одно и то же,
    // а `state` показывает то, с чем уйдёт следующая копия.
    assert_eq!(shell.cycle_verify(), Outcome::Done);
    assert_eq!(shell.verify_mode(), tn_fs::ops::VerifyMode::Size);
    assert!(
        shell
            .state_json()
            .contains("\"transfer\":{\"verify\":\"size\"}")
    );
    assert_eq!(
        shell.jobs.verify(),
        shell.verify_mode(),
        "очередь знает то же"
    );
    for expected in ["size-crc32", "size-sha256", "off"] {
        assert_eq!(shell.cycle_verify(), Outcome::Done);
        assert_eq!(shell.verify_mode().id(), expected);
        assert_eq!(
            shell.jobs.verify(),
            shell.verify_mode(),
            "очередь знает то же"
        );
    }
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn a_copy_with_verification_succeeds_and_says_nothing_about_failures() {
    // Удачная копия под проверкой — обычная копия: `verify_failed` пуст, отчёт не превращается в
    // отчёт о проверке. Обратное (порча) проверено в `tn-fs`: там порчу можно изобразить.
    let left = work_dir("verify-copy-left");
    let right = work_dir("verify-copy-right");
    std::fs::write(left.join("a.txt"), b"aaa").expect("файл");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.set_verify("sha256"), Outcome::Done);
    assert!(matches!(shell.dispatch(Command::MarkFiles), Outcome::Done));
    assert!(matches!(
        shell.copy_selection(ConflictPolicy::Ask),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );
    assert_eq!(std::fs::read(right.join("a.txt")).expect("копия"), b"aaa");
    let last = shell.last_op().expect("итог операции");
    assert!(last.report.verify_failed.is_empty(), "{:?}", last.report);
    assert_eq!(last.report.files, 1);
    assert!(
        shell.state_json().contains("\"verify_failed\":[]"),
        "отчёт о проверке виден и пуст"
    );
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn progress_reports_measured_totals_and_current_file() {
    use tn_fs::ops::Control as _;

    let progress = crate::jobs::Progress::new();
    assert_eq!(progress.current_file(), None);
    assert_eq!(progress.file_done(), 0);
    assert_eq!(progress.file_total(), 0);

    progress.start_file(std::path::Path::new("/tmp/first.bin"), 1024);
    assert_eq!(progress.current_file().as_deref(), Some("first.bin"));
    assert_eq!(progress.file_total(), 1024);
    assert_eq!(progress.file_done(), 0);

    progress.add_bytes(256);
    assert_eq!(progress.file_done(), 256);
    assert_eq!(progress.bytes(), 256);

    progress.start_file(std::path::Path::new("/tmp/second.bin"), 512);
    assert_eq!(progress.current_file().as_deref(), Some("second.bin"));
    assert_eq!(progress.file_total(), 512);
    assert_eq!(
        progress.file_done(),
        0,
        "новый файл сбрасывает счётчик файла"
    );
    progress.add_bytes(512);
    progress.add_file();
    assert_eq!(progress.files(), 1);
    assert_eq!(progress.bytes(), 768);
}
