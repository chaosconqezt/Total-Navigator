//! Раскладка, вкладки, история, диски, ветка, синхронизация, командная строка — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn refused_close_of_a_partially_locked_tab_does_not_pollute_reopen_history() {
    let base = work_dir("partial-lock-reopen");
    let mut tabs = TabbedPane::new(&base);
    tabs.open(base.join("second"));
    assert_eq!(tabs.toggle_lock(true), 2);
    assert!(!tabs.close(), "частичная блокировка запрещает закрытие");
    assert_eq!(
        tabs.reopen(),
        None,
        "отказанная вкладка не попадает в историю закрытий"
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_background_tab_loads_its_directory_when_first_activated() {
    let dir = work_dir("background-tab-load");
    std::fs::write(dir.join("visible.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.dispatch(Command::NewTabBackground), Outcome::Done);
    assert_eq!(shell.tabs_count(Side::Left), 2);
    assert_eq!(shell.dispatch(Command::NextTab), Outcome::Done);
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|entry| entry.name() == "visible.txt"),
        "фоновая вкладка загружена при первом выборе"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn swapping_active_panes_carries_side_owned_state_with_the_panes() {
    let left = work_dir("swap-state-left");
    let right = work_dir("swap-state-right");
    let mut shell = Shell::new_at(&left, &right).expect("оболочка");
    shell.branch[Side::Left.index()] = true;
    shell.branch_failed[Side::Left.index()] = vec![(left.join("nested"), "failed".to_string())];
    shell.scan_failed[Side::Left.index()] = Some("partial-left".to_string());
    let stamp = DirStamp::take(&left);
    shell.watch_stamps[Side::Left.index()] = Some(stamp.clone());
    assert_eq!(shell.dispatch(Command::SwapPanes), Outcome::Done);
    assert!(shell.branch[Side::Right.index()]);
    assert_eq!(
        shell.branch_failed[Side::Right.index()][0].0,
        left.join("nested")
    );
    assert_eq!(
        shell.scan_failed[Side::Right.index()].as_deref(),
        Some("partial-left")
    );
    assert_eq!(shell.watch_stamps[Side::Right.index()], Some(stamp));
    let _ = std::fs::remove_dir_all(left);
    let _ = std::fs::remove_dir_all(right);
}

#[test]
fn the_command_line_runs_in_the_panel_directory_and_keeps_a_history() {
    let dir = work_dir("cmdline");
    std::fs::write(dir.join("marker.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    // Одна и та же проверка разными словами платформы: `ls` на Windows нет.
    let list = if cfg!(windows) {
        "dir marker.txt"
    } else {
        "ls marker.txt"
    };

    // Пустая строка — не команда: запускать нечего.
    assert_eq!(
        shell.command_line_exec(),
        Outcome::Error("command-line-empty".to_string())
    );
    shell.command_line_set(list);
    assert_eq!(shell.command_line(), list);
    assert!(matches!(shell.command_line_exec(), Outcome::Question(_)));
    let output = shell.command_output().unwrap_or_default();
    assert!(
        output.contains("marker.txt"),
        "команда шла в каталоге панели: {output}"
    );
    assert_eq!(shell.command_history().len(), 1, "команда попала в историю");

    // Повтор не дублирует историю, а листание возвращает прошлую команду.
    shell.command_line_set(list);
    assert!(matches!(shell.command_line_exec(), Outcome::Question(_)));
    assert_eq!(shell.command_history().len(), 1, "дубль не копится");
    shell.command_line_set("");
    assert!(matches!(shell.command_line_step(-1), Outcome::Done));
    assert_eq!(shell.command_line(), list, "стрелка вверх дала историю");
    assert!(
        matches!(shell.command_line_clear(), Outcome::Done),
        "строка очищена"
    );
    assert_eq!(shell.command_line(), "");
}

/// `Ctrl+B` — ветка: в панели видны файлы вложенных каталогов, а `Backspace`
/// из ветки выходит, не уезжая в родительский каталог.
#[test]
fn ctrl_b_shows_the_branch_and_backspace_leaves_it() {
    let dir = work_dir("branch");
    // Строка ветки — подпись пути от корня с `/` на любой платформе, а не
    // путь с разделителем ОС: так её и видит протокол.
    let inner = "sub/inner.txt".to_string();
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    std::fs::write(dir.join("top.txt"), b"top").expect("файл");
    std::fs::write(dir.join("sub").join("inner.txt"), b"inner").expect("файл");

    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let names = |shell: &Shell| -> Vec<String> {
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.display().to_string())
            .collect()
    };
    assert!(!names(&shell).contains(&inner));
    assert!(!shell.branch(Side::Left));

    assert_eq!(shell.press("ctrl-b"), Outcome::Done);
    shell.settle_scans();
    assert!(shell.branch(Side::Left), "режим включён");
    let after = names(&shell);
    assert!(after.contains(&"top.txt".to_string()), "{after:?}");
    assert!(after.contains(&inner), "{after:?}");
    // Каталог в ветке — не строка списка: он контейнер, а не элемент.
    assert!(!after.contains(&"sub".to_string()), "{after:?}");

    // Выход из ветки остаётся в том же каталоге: это режим, а не переход.
    assert_eq!(shell.press("backspace"), Outcome::Done);
    shell.settle_scans();
    assert!(!shell.branch(Side::Left), "режим выключен");
    assert_eq!(shell.pane(Side::Left).location(), dir);
    assert!(!names(&shell).contains(&inner));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ветка знает, что часть дерева закрыта: счёт непрочитанного уходит в
/// `state`, а причина — в строку подсказки. Молча выпавший каталог читался
/// бы как «файлов нет», хотя они есть.
#[test]
fn the_branch_says_which_directories_it_could_not_read() {
    let dir = work_dir("branch-failed");
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    std::fs::write(dir.join("top.txt"), b"top").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert!(
        !shell.hint_line().contains("не прочитано"),
        "полное чтение ничего не обещает: {}",
        shell.hint_line()
    );

    // Обход ответил, что каталог закрыт: так приходит ветка с чужим каталогом.
    shell.branch_failed[Side::Left.index()] =
        vec![(PathBuf::from("sub"), "нет доступа".to_string())];
    let hint = shell.hint_line();
    assert!(
        hint.contains("не прочитано каталогов: 1"),
        "в подсказке счёт: {hint}"
    );
    assert!(hint.contains("sub"), "и адрес: {hint}");
    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state — JSON");
    assert_eq!(state["left"]["branch_failed"], 1, "счёт виден протоколу");

    // Подсказка — на экране, а не только в поле `state`: человек, читающий
    // текстовый экран, обязан видеть, что дерево показано не целиком.
    let screen = shell.render();
    assert!(
        screen.contains("не прочитано каталогов: 1"),
        "подсказка доехала до экрана: {screen}"
    );
    // И она стоит до итоговой строки: `status` остаётся последней строкой.
    let last = screen.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("status:"),
        "последняя строка — итог: {last}"
    );

    // Полное чтение панели стирает жалобу: список снова полный.
    let path = shell.pane(Side::Left).location().to_path_buf();
    shell.request_scan(Side::Left, &path, false, true);
    shell.settle_scans();
    assert!(
        !shell.hint_line().contains("не прочитано"),
        "жалоба не пережила полное чтение: {}",
        shell.hint_line()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Сводка панели видна снаружи (её показывает нижняя полоса) и считает
/// отмеченное из всего — как в первой версии.
#[test]
fn the_pane_summary_is_visible_from_the_shell() {
    let dir = work_dir("summary");
    std::fs::write(dir.join("one.txt"), vec![b'x'; 2048]).expect("файл");
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    let empty = shell.pane_summary(Side::Left);
    assert!(empty.starts_with("0 Б из 2 Кб"), "{empty}");
    assert!(empty.contains("файлов: 0 из 1"), "{empty}");
    assert!(empty.contains("папок: 0 из 1"), "{empty}");
    // Строки: `..`, каталог `sub`, файл — встаём на файл и отмечаем его.
    shell.press("down");
    shell.press("down");
    shell.press("insert"); // `Space` — размер каталога, отметка — `Insert`
    let marked = shell.pane_summary(Side::Left);
    assert!(marked.starts_with("2 Кб из 2 Кб"), "{marked}");
    assert!(marked.contains("файлов: 1 из 1"), "{marked}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_closed_tab_comes_back() {
    // `Ctrl+Alt+T`: закрытая вкладка возвращается, а когда возвращать нечего —
    // это ошибка, а не тишина.
    let left = work_dir("reopen-left");
    let right = work_dir("reopen-right");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    let _ = shell.dispatch(Command::NewTab);
    shell.settle_scans();
    assert_eq!(shell.tabs(Side::Left).count(), 2);
    let _ = shell.dispatch(Command::CloseTab);
    assert_eq!(shell.tabs(Side::Left).count(), 1);
    assert_eq!(
        shell.tabs(Side::Left).closed_count(),
        1,
        "закрытие запомнено"
    );

    let _ = shell.dispatch(Command::ReopenTab);
    shell.settle_scans();
    assert_eq!(shell.tabs(Side::Left).count(), 2, "вкладка вернулась");
    assert_eq!(
        shell.tabs(Side::Left).closed_count(),
        0,
        "история закрытий пуста"
    );

    match shell.dispatch(Command::ReopenTab) {
        Outcome::Error(code) => assert_eq!(code, "no-closed-tab"),
        other => panic!("ожидалась ошибка, пришло {other:?}"),
    }
}

#[test]
fn the_shortcut_lands_in_the_other_pane() {
    // «Создать ярлык…»: файл под курсором левой панели, ярлык — в каталоге
    // правой (в TC ярлык появляется у цели, когда панели смотрят в одно место).
    let left = work_dir("link-left");
    let right = work_dir("link-right");
    std::fs::write(left.join("report.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&left).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Right, &right);
    shell.settle_scans();
    cursor_to(&mut shell, "report.txt");
    // Сначала вопрос, называет будущий ярлык; задача — по «да».
    assert!(matches!(
        shell.dispatch(Command::Shortcut),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().cloned().expect("вопрос о ярлыке открыт");
    assert!(
        dialog.prompt.contains("report - ярлык.txt"),
        "вопрос называет будущий ярлык: {}",
        dialog.prompt
    );
    let outcome = shell.dialog_accept();
    if cfg!(unix) {
        assert_eq!(outcome, Outcome::Done, "{outcome:?}");
        let link = right.join("report - ярлык.txt");
        assert!(link.symlink_metadata().is_ok(), "ярлык создан: {link:?}");
    } else {
        assert!(matches!(outcome, Outcome::Error(_)), "на Windows — отказ");
    }
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn a_cancelled_shortcut_question_writes_nothing() {
    let left = work_dir("link-cancel-left");
    let right = work_dir("link-cancel-right");
    std::fs::write(left.join("report.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&left).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Right, &right);
    shell.settle_scans();
    cursor_to(&mut shell, "report.txt");
    assert!(matches!(
        shell.dispatch(Command::Shortcut),
        Outcome::Question(_)
    ));
    let _ = shell.dialog_cancel();
    assert!(
        right
            .join("report - ярлык.txt")
            .symlink_metadata()
            .is_err(),
        "отмена вопроса — и ярлыка нет"
    );
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn swap_panes_exchanges_the_active_tabs_and_the_all_variant_the_stacks() {
    // `Ctrl+U` меняет активные вкладки, `Ctrl+Shift+U` — панели целиком:
    // раньше обе команды делали одно и то же, и вкладки переезжали вместе
    // с историей, чего TC не делает.
    let left = work_dir("swap-left");
    let right = work_dir("swap-right");
    let deep = left.join("sub");
    std::fs::create_dir_all(&deep).expect("подкаталог");
    let mut shell = Shell::new(&left).expect("оболочка");
    shell.settle_scans();
    shell.navigate(Side::Right, &right);
    shell.settle_scans();
    shell.navigate(Side::Left, &deep);
    shell.settle_scans();

    assert_eq!(shell.dispatch(Command::SwapPanes), Outcome::Done);
    assert_eq!(
        shell.pane(Side::Left).location(),
        right.as_path(),
        "активная вкладка левой панели стала правой"
    );
    assert_eq!(
        shell.pane(Side::Right).location(),
        deep.as_path(),
        "и наоборот"
    );

    assert_eq!(shell.dispatch(Command::SwapPanesAll), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).location(), deep.as_path());
    assert_eq!(shell.pane(Side::Right).location(), right.as_path());
    let _ = std::fs::remove_dir_all(&left);
    let _ = std::fs::remove_dir_all(&right);
}

#[test]
fn layout_activation_and_hiding_are_state_not_decoration() {
    // «Панели одна над другой», «Скрыть неактивную панель», «Левая/Правая
    // панель»: всё это видно в `state` и в экране, а не только в окне.
    let dir = work_dir("layout");
    std::fs::write(dir.join("one.txt"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();

    assert_eq!(shell.dispatch(Command::ActivateRight), Outcome::Done);
    assert_eq!(shell.active(), Side::Right);
    assert_eq!(shell.dispatch(Command::PanelsStacked), Outcome::Done);
    assert!(shell.layout().stacked, "панели друг под друга");
    assert!(shell.state_json().contains("\"stacked\":true"));

    assert_eq!(shell.dispatch(Command::HideInactivePane), Outcome::Done);
    let screen = shell.render();
    assert!(
        !screen.contains("---- left ----"),
        "неактивная панель скрыта: {screen}"
    );
    assert!(screen.contains("---- right ----"), "{screen}");
    assert_eq!(shell.dispatch(Command::ActivateLeft), Outcome::Done);
    assert!(
        !shell.render().contains("---- right ----"),
        "после переключения скрыта правая панель"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_favorites_and_chains_are_lists_you_can_pick_from() {
    // Список с выбором: `Enter` ведёт панель в выбранный каталог. Раньше
    // такого окна не было вовсе, и «История каталогов» была крестиком.
    let dir = work_dir("lists");
    std::fs::create_dir_all(dir.join("sub/deep")).expect("каталоги");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);
    shell.settle_scans();

    assert!(matches!(
        shell.dispatch(Command::HistoryList),
        Outcome::Question(_)
    ));
    let items: Vec<String> = shell
        .dialog()
        .expect("список истории")
        .pick_items()
        .to_vec();
    assert!(
        items
            .iter()
            .any(|item| Path::new(item).file_name().and_then(|name| name.to_str()) == Some("sub")),
        "история помнит подкаталог: {items:?}"
    );
    // Первая строка списка — свежая: подкаталог. `Enter` возвращает туда.
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));

    // Цепочки навигации: предки каталога, от корня к нему.
    assert!(matches!(
        shell.dispatch(Command::NavChains),
        Outcome::Question(_)
    ));
    let chains = shell.dialog().expect("цепочки").pick_items().to_vec();
    assert!(
        chains
            .last()
            .is_some_and(
                |last| Path::new(last).file_name().and_then(|name| name.to_str()) == Some("sub")
            ),
        "{chains:?}"
    );
    // Вопрос закрывается ответом: открытый список цепочек держит следующий вопрос в очереди
    // — а не выбрасывает его.
    assert_eq!(shell.dialog_cancel(), Outcome::Done);

    // Избранное: первая строка добавляет текущий каталог.
    assert!(matches!(
        shell.dispatch(Command::Favorites),
        Outcome::Question(_)
    ));
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert_eq!(shell.favorites().len(), 1, "каталог в избранном");
    assert!(matches!(
        shell.dispatch(Command::Favorites),
        Outcome::Question(_)
    ));
    assert_eq!(shell.dialog_pick_step(1), Outcome::Done);
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editing_the_path_and_switching_drives_lead_the_panel() {
    // «Редактировать путь в заголовке панели» — диалог с готовым путём.
    let dir = work_dir("editpath");
    std::fs::create_dir_all(dir.join("target")).expect("каталог");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    assert!(matches!(
        shell.dispatch(Command::EditPath),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("диалог пути");
    assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Path);
    assert_eq!(dialog.text, dir.display().to_string(), "путь уже набран");
    shell.dialog_select_all();
    shell.dialog_type(dir.join("target").to_str().unwrap_or_default());
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert_eq!(shell.pane(Side::Left).location(), dir.join("target"));

    // Диски: список не пуст, и «следующий диск» не оставляет панель на месте,
    // если в системе есть куда идти.
    let drives = Shell::drives();
    assert!(!drives.is_empty(), "хотя бы корень");
    let before = shell.pane(Side::Left).location().to_path_buf();
    // Переход может и не случиться (точка монтирования недоступна) — тогда
    // команда честно отвечает ошибкой, а панель остаётся на месте.
    match shell.dispatch(Command::NextDrive) {
        Outcome::Done => assert_ne!(shell.pane(Side::Left).location(), before.as_path()),
        Outcome::Error(_) => assert_eq!(shell.pane(Side::Left).location(), before.as_path()),
        other => panic!("неожиданный исход: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sync_watch_filters_and_excludes_are_switches_that_do_something() {
    // Синхронная смена каталогов, слежение за каталогами, пресеты фильтра и
    // список исключений — четыре переключателя, и у каждого видимое следствие.
    let dir = work_dir("switches");
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    std::fs::write(dir.join("photo.png"), b"x").expect("файл");
    std::fs::write(dir.join("note.txt"), b"x").expect("файл");
    std::fs::write(dir.join("draft.txt~"), b"x").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();

    // Синхронизация: правая панель идёт туда же, куда левая.
    assert_eq!(shell.dispatch(Command::SyncDirs), Outcome::Done);
    assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);
    shell.settle_scans();
    assert_eq!(shell.pane(Side::Right).location(), dir.join("sub"));
    assert_eq!(
        shell.dispatch(Command::SyncDirs),
        Outcome::Done,
        "выключили"
    );

    // Слежение: файл появился снаружи — опрос это видит.
    assert_eq!(shell.dispatch(Command::WatchDirs), Outcome::Done);
    std::fs::write(dir.join("sub/fresh.txt"), b"x").expect("файл");
    assert!(shell.poll_dirs(), "опрос заметил изменение");
    shell.settle_scans();
    assert!(
        shell
            .pane(Side::Left)
            .rows()
            .iter()
            .any(|entry| entry.name().to_string_lossy() == "fresh.txt"),
        "новый файл в панели"
    );

    // Возвращаемся в исходный каталог: пресеты проверяются на нём.
    assert_eq!(shell.navigate(Side::Left, &dir), Outcome::Done);
    shell.settle_scans();

    // Пресет «Изображения» и «Все файлы».
    shell.dispatch(Command::ViewDetailed);
    assert_eq!(shell.dispatch(Command::FilterImages), Outcome::Done);
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.name().to_string_lossy().to_string())
        .collect();
    assert!(names.iter().any(|name| name == "photo.png"), "{names:?}");
    assert!(!names.iter().any(|name| name == "note.txt"), "{names:?}");
    assert_eq!(shell.dispatch(Command::FilterAll), Outcome::Done);

    // Список исключений: `draft.txt~` пропадает, остальные остаются.
    assert_eq!(shell.dispatch(Command::ExcludeList), Outcome::Done);
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.name().to_string_lossy().to_string())
        .collect();
    assert!(!names.iter().any(|name| name == "draft.txt~"), "{names:?}");
    assert!(names.iter().any(|name| name == "note.txt"), "{names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Аудит 011, A8: вывод команды копился в память целиком — `find /` или `cat` гигабайтного
/// файла задавали объём памяти процесса. Теперь удерживается ровно потолок, остаток читается
/// «в никуда» (иначе команда встала бы на полном канале) и называется обрезанным.
#[cfg(unix)]
#[test]
fn command_output_is_capped_so_a_chatty_command_does_not_decide_our_memory() {
    let dir = work_dir("cmdcap");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.command_line_set("head -c 300000 /dev/zero | tr '\\0' x");

    assert!(matches!(shell.command_line_exec(), Outcome::Question(_)));
    let output = shell.command_output().expect("отчёт о команде");

    assert!(output.contains("вывод обрезан"), "{output:.200}");
    assert!(
        output.contains("код возврата: 0"),
        "команда дошла до конца: {output:.200}"
    );
    let shown = output
        .lines()
        .find(|line| line.starts_with('x'))
        .map(str::len)
        .expect("строка с выводом");
    assert_eq!(
        shown,
        crate::compare::COMMAND_OUTPUT_CAP,
        "удержан ровно потолок, не больше"
    );
    assert!(
        output.len() < crate::compare::COMMAND_OUTPUT_CAP + 256,
        "хвост не удержан: {}",
        output.len()
    );
}

// Панели, вкладки и фильтр — модель под мышь

/// Доля панелей — состояние модели: её видит `state`, её тянет мышь, и за пределы
/// `0.2..=0.8` она не выходит **отказом**, а не подрезкой: подрезанное число соврало бы
/// про жест.
#[test]
fn the_panel_split_is_model_state_and_refuses_the_edges() {
    let dir = work_dir("split");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert_eq!(
        shell.layout().split,
        PANEL_SPLIT_EQUAL,
        "по умолчанию поровну"
    );
    assert!(matches!(shell.set_panel_split(0.7), Outcome::Done));
    assert_eq!(shell.layout().split, 0.7);
    assert!(
        !shell.layout().equal,
        "сдвинутая граница — уже не «поровну»"
    );

    // Края: 0.1 и 0.95 — отказ с тем же числом, что просили.
    match shell.set_panel_split(0.1) {
        Outcome::Error(text) => assert!(text.starts_with("split-out-of-range: 0.10"), "{text}"),
        other => panic!("ожидался отказ: {other:?}"),
    }
    assert_eq!(shell.layout().split, 0.7, "отказ не двигает долю");
    // Границы включены: 0.2 и 0.8 — законные.
    assert!(matches!(
        shell.set_panel_split(PANEL_SPLIT_MIN),
        Outcome::Done
    ));
    assert!(matches!(
        shell.set_panel_split(PANEL_SPLIT_MAX),
        Outcome::Done
    ));

    // «Поровну» из меню — это и флаг, и само число: окно и `state` читают одно.
    assert!(matches!(
        shell.dispatch(Command::PanelsEqualSize),
        Outcome::Done
    ));
    assert_eq!(shell.layout().split, PANEL_SPLIT_EQUAL);
    assert!(shell.layout().equal);
}

/// Клик по заголовку колонки: другой столбец — по возрастанию, тот же — переворот.
/// Правило живёт в `Pane::set_sort_key`, поэтому окно и `Ctrl+F3..F6` не могут разойтись.
#[test]
fn clicking_the_same_column_twice_flips_the_order() {
    let dir = work_dir("sort-column");
    std::fs::write(dir.join("b.txt"), b"22222").expect("файл");
    std::fs::write(dir.join("a.txt"), b"1").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Имя — по возрастанию (умолчание панели): первый клик по «Размеру» ставит размер.
    assert!(matches!(
        shell.sort_column(Side::Left, SortKey::Size),
        Outcome::Done
    ));
    let sort = shell.pane(Side::Left).sort();
    assert_eq!(sort.key, SortKey::Size);
    assert!(sort.ascending, "другая колонка — по возрастанию");
    // Повторный клик по той же — переворот.
    assert!(matches!(
        shell.sort_column(Side::Left, SortKey::Size),
        Outcome::Done
    ));
    assert!(
        !shell.pane(Side::Left).sort().ascending,
        "тот же столбец — переворот"
    );
    // Соседняя колонка начинает с возрастания, а не с унаследованного направления.
    assert!(matches!(
        shell.sort_column(Side::Left, SortKey::Name),
        Outcome::Done
    ));
    assert!(shell.pane(Side::Left).sort().ascending);
}

/// Вкладки мышью: клик выбирает, перетаскивание переставляет, активная едет вместе с
/// вкладкой. Номеров нет — отказ, а не «ближайшая».
#[test]
fn tabs_are_selected_and_moved_like_a_mouse_drag() {
    let dir = work_dir("tabs-mouse");
    for name in ["one", "two", "three"] {
        std::fs::create_dir_all(dir.join(name)).expect("каталог");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    for name in ["one", "two", "three"] {
        shell.tabs_mut(Side::Left).open(dir.join(name));
    }
    assert_eq!(shell.tabs(Side::Left).count(), 4, "корень и три вкладки");

    // Клик по первой вкладке — она активна.
    assert!(matches!(shell.tab_select(Side::Left, 0), Outcome::Done));
    assert_eq!(shell.tabs(Side::Left).active_index(), 0);
    assert_eq!(
        shell.pane(Side::Left).location(),
        dir.as_path(),
        "нулевая вкладка — корневой каталог"
    );
    // Номера нет — отказ.
    assert_eq!(
        shell.tab_select(Side::Left, 9),
        Outcome::Error("no-tab: 9".to_string())
    );

    // Перетаскивание: вкладка 0 на место 2 — она же и активна (работаешь в той, что тянул).
    assert!(matches!(shell.tab_move(Side::Left, 0, 2), Outcome::Done));
    assert_eq!(shell.tabs(Side::Left).active_index(), 2);
    assert_eq!(
        shell.pane(Side::Left).location(),
        dir.as_path(),
        "вкладка переехала вместе с каталогом"
    );
    // Перестановка неактивной не уводит курсор с текущей.
    assert!(matches!(shell.tab_select(Side::Left, 0), Outcome::Done));
    assert!(matches!(shell.tab_move(Side::Left, 2, 3), Outcome::Done));
    assert_eq!(
        shell.tabs(Side::Left).active_index(),
        0,
        "активная осталась"
    );
    assert_eq!(
        shell.tab_move(Side::Left, 0, 9),
        Outcome::Error("no-tab: 0 -> 9".to_string())
    );
}

/// Drop-путь открывает обычный диалог F5/F6 и подставляет каталог назначения;
/// он не запускает файловую операцию в обход подтверждений и конфликтов.
#[test]
fn panel_drop_uses_the_existing_transfer_dialog() {
    let dir = work_dir("panel-drop-dialog");
    let destination = dir.join("destination folder");
    std::fs::create_dir_all(&destination).expect("каталог назначения");
    let source = dir.join("source.txt");
    std::fs::write(&source, b"payload").expect("источник");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let row = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .position(|entry| entry.path() == source.as_path())
        .expect("строка источника");
    assert!(matches!(
        shell.panel_drop_transfer(Side::Left, row, &destination, true),
        Outcome::Question(_)
    ));
    let dialog = shell.dialog().expect("обычный диалог передачи");
    assert_eq!(dialog.title, "Копировать");
    assert_eq!(dialog.text, destination.to_string_lossy().as_ref());
}

/// «Показано N из M»: строка `..` не запись каталога, иначе при включённом фильтре
/// пустая панель показывала бы `1 из 1`.
#[test]
fn the_filter_counts_what_is_shown_and_what_is_there() {
    let dir = work_dir("filter-counts");
    for name in ["a.txt", "b.txt", "c.log"] {
        std::fs::write(dir.join(name), b"x").expect("файл");
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let (shown, total) = shell.pane(Side::Left).counts();
    assert_eq!((shown, total), (3, 3), "без фильтра показано всё");
    assert!(matches!(shell.set_filter("*.txt"), Outcome::Done));
    let (shown, total) = shell.pane(Side::Left).counts();
    assert_eq!(
        (shown, total),
        (2, 3),
        "фильтр сузил список, `..` не считается"
    );
    assert!(matches!(shell.set_filter("*.png"), Outcome::Done));
    assert_eq!(
        shell.pane(Side::Left).counts(),
        (0, 3),
        "пустая панель честно говорит «0 из 3»"
    );
    shell.dispatch_switch(Side::Right);
    assert!(matches!(shell.clear_filter(Side::Left), Outcome::Done));
    assert_eq!(
        shell.pane(Side::Left).filter(),
        "",
        "крестик сбрасывает указанную панель, не активную"
    );
    assert_eq!(shell.pane(Side::Left).counts(), (3, 3));
}
