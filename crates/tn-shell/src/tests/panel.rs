//! Список попаданий панелью (`FM-69`) и сохранённые запросы (`FM-65`) — приёмка карточек.
//!
//! Обе проверяются дверями `Shell` — тем же, чем ходят окно и протокол. Слитая пара не случайна:
//! список и сохранённый запрос держатся за одну структуру входа (`SearchQuery`), и пересечение у
//! них одно — «текущая панель» перестаёт быть местом, когда панель показывает список.

use super::*;

use tn_core::keys::{Chord, KeyMap};

/// Три каталога с файлом в каждом и цель для копии — приёмка «три каталога → отметки → `F5`».
fn three_dirs(name: &str) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    let target = dir.join("target");
    std::fs::create_dir_all(&target).expect("целевой каталог");
    for folder in ["one", "two", "three"] {
        std::fs::create_dir_all(dir.join(folder)).expect("каталог");
        std::fs::write(dir.join(folder).join(format!("{folder}.txt")), folder).expect("файл");
    }
    // Второй каталог — цель: `F5` копирует в другую панель.
    let mut shell = Shell::new_at(&dir, &target).expect("оболочка");
    shell.settle_scans();
    (shell, dir)
}

fn run_search(shell: &mut Shell, mask: &str) {
    assert!(matches!(shell.search_start(mask, "", true), Outcome::Done));
    shell.wait_jobs(std::time::Duration::from_secs(30));
}

/// Панель, показывающая все три файла.
fn panel_with_three(shell: &mut Shell) -> PathBuf {
    run_search(shell, "*.txt");
    assert!(matches!(shell.search_to_panel(), Outcome::Done));
    let pane = shell.pane(Side::Left);
    assert_eq!(pane.rows().len(), 3, "три попадания — три строки");
    for entry in pane.rows() {
        assert!(
            entry.kind() == EntryKind::File,
            "список не притворяется каталогом: {} — файл",
            entry.display()
        );
    }
    shell.pane(Side::Left).location().to_path_buf()
}

#[test]
fn marks_from_three_catalogs_copy_to_the_other_pane() {
    let (mut shell, dir) = three_dirs("panel-copy");
    panel_with_three(&mut shell);
    // Отметки — по строкам списка; пути у них настоящие, из трёх разных каталогов.
    // `Insert` после отметки сам ведёт курсор вниз (как в TC) — трёх нажатий хватает.
    for _ in 0..3 {
        shell.press("insert");
    }
    assert_eq!(shell.pane(Side::Left).marked_count(), 3);
    assert!(matches!(
        shell.dispatch(Command::Copy),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    for folder in ["one", "two", "three"] {
        assert!(
            dir.join("target").join(format!("{folder}.txt")).exists(),
            "файл из {folder} доехал до целевого каталога"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sorting_moves_rows_but_not_marks() {
    let (mut shell, dir) = three_dirs("panel-sort");
    panel_with_three(&mut shell);
    let order_before: Vec<PathBuf> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.path().to_path_buf())
        .collect();
    shell.press("insert");
    // Отметка — на файле, который стоял вторым: после переворота он уедет на другую строку.
    let marked = shell.pane(Side::Left).marked()[0].path().to_path_buf();
    // Список уже по имени: `SortByName` по текущему ключу переворачивает порядок (как в TC).
    shell.dispatch(Command::SortByName);
    let order_after: Vec<PathBuf> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.path().to_path_buf())
        .collect();
    assert_ne!(order_before, order_after, "порядок строк правда изменился");
    let marks: Vec<PathBuf> = shell
        .pane(Side::Left)
        .marked()
        .iter()
        .map(|entry| entry.path().to_path_buf())
        .collect();
    assert_eq!(
        marks,
        vec![marked.clone()],
        "отметка уехала бы на чужой файл"
    );
    let row = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .position(|entry| entry.path() == marked.as_path())
        .expect("отмеченный файл на месте");
    assert!(
        shell.pane(Side::Left).is_marked_row(row),
        "отметка стоит на строке своего файла, а не на прежнем номере"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn enter_from_the_list_goes_to_the_real_catalog_and_the_list_closes() {
    let (mut shell, dir) = three_dirs("panel-enter");
    panel_with_three(&mut shell);
    // Курсор на втором файле: `two/two.txt`.
    shell.press("down");
    let path = shell
        .pane(Side::Left)
        .cursor_entry()
        .expect("строка")
        .path()
        .to_path_buf();
    assert!(matches!(shell.press("enter"), Outcome::Done));
    shell.settle_scans();
    assert_eq!(
        shell.pane(Side::Left).location(),
        path.parent().expect("каталог файла"),
        "Enter уводит в настоящий каталог файла, а не «внутрь папки из результата»"
    );
    assert_eq!(
        shell
            .pane(Side::Left)
            .cursor_entry()
            .map(|entry| entry.path().to_path_buf()),
        Some(path.clone()),
        "курсор встал на найденный файл"
    );
    assert!(
        shell.state_json().contains("\"virtual\":null"),
        "список закрылся: панель снова каталог"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_list_has_no_dot_entries_and_refresh_repeats_the_search() {
    let (mut shell, dir) = three_dirs("panel-refresh");
    let root = panel_with_three(&mut shell);
    let names: Vec<String> = shell
        .pane(Side::Left)
        .rows()
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    assert!(
        !names.iter().any(|name| name == "." || name == ".."),
        "у списка нет `.` и `..`: {names:?}"
    );
    // «Обновить» в списке — перезапуск того же поиска, а не чтение каталога. Файл, появившийся
    // после первого обхода, обязан попасть в обновлённый список: иначе «обновить» ничего не делает.
    std::fs::write(dir.join("two").join("late.txt"), b"late").expect("новый файл");
    let before = shell.pane(Side::Left).rows().len();
    assert!(matches!(
        shell.dispatch(Command::Refresh),
        Outcome::Queued(_)
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        shell.pane(Side::Left).rows().len(),
        before + 1,
        "список пересчитан тем же поиском и остался списком"
    );
    assert!(
        shell.dialog().is_none(),
        "обновление пересчитывает виртуальную панель без отдельного окна попаданий"
    );
    assert!(
        shell.state_json().contains("\"kind\":\"search\""),
        "панель всё ещё виртуальная"
    );
    assert_eq!(
        shell.pane(Side::Left).location(),
        root,
        "каталог панели не уехал"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn state_shows_the_real_paths_of_the_list_and_escape_returns_the_catalog() {
    let (mut shell, dir) = three_dirs("panel-state");
    panel_with_three(&mut shell);
    let state = shell.state_json();
    assert!(
        state.contains("\"virtual\":{\"kind\":\"search\""),
        "блок списка есть: {state}"
    );
    for folder in ["one", "two", "three"] {
        assert!(
            state.contains(&format!("{folder}.txt")),
            "агент видит путь файла из {folder}, а не только подпись"
        );
    }
    assert!(
        state.contains("\"display\":\"one/one.txt\""),
        "подпись — путь от корня поиска: {state}"
    );
    // `Esc` возвращает обычный вид и снимает отметки — они про чужой список.
    shell.press("insert");
    assert!(shell.pane(Side::Left).marked_count() > 0);
    assert!(matches!(shell.press("escape"), Outcome::Done));
    shell.settle_scans();
    assert!(
        shell.state_json().contains("\"virtual\":null"),
        "список закрыт: панель снова каталог"
    );
    assert_eq!(shell.pane(Side::Left).marked_count(), 0, "отметки сняты");
    assert!(
        shell.state_json().contains("отметок снято: 1"),
        "и об этом сказано словами: {}",
        shell.state_json()
    );
    assert_eq!(
        shell.pane(Side::Left).rows().len(),
        5,
        "виден каталог: `..`, target, one, two, three"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Сохранённые запросы (`FM-65`) --------------------------------------

/// Оболочка с собственным файлом запросов: прогон не трогает настоящий конфиг.
fn queries_shell(name: &str) -> (Shell, PathBuf, PathBuf) {
    let (mut shell, dir) = three_dirs(name);
    let config = dir.join("config");
    std::fs::create_dir_all(&config).expect("каталог настроек теста");
    shell.set_queries_path(config.join("queries.json"));
    (shell, dir, config)
}

#[test]
fn a_saved_query_gives_the_same_report_after_a_restart() {
    let (mut shell, dir, config) = queries_shell("queries-restart");
    run_search(&mut shell, "*.txt");
    let before = shell.search_state().report.clone().expect("отчёт");
    assert!(matches!(shell.search_save_query(), Outcome::Question(_)));
    shell.dialog_type("все txt");
    assert!(matches!(shell.dialog_choose(Choice::Ok), Outcome::Done));
    assert!(
        config.join("queries.json").exists(),
        "файл запросов записан"
    );
    assert_eq!(shell.saved_queries().len(), 1);

    // Перезапуск: новое состояние читает тот же файл и запускает тот же запрос.
    let mut again = Shell::new_at(
        &shell.pane(Side::Left).location().to_path_buf(),
        &dir.join("target"),
    )
    .expect("оболочка после перезапуска");
    again.set_queries_path(config.join("queries.json"));
    again.load_saved_queries();
    again.settle_scans();
    let line = again.saved_queries()[0].line();
    assert!(matches!(again.saved_query_run(&line), Outcome::Done));
    again.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        again
            .search_state()
            .report
            .as_ref()
            .map(|report| report.hits.len()),
        Some(before.hits.len()),
        "тот же запрос на том же дереве даёт тот же отчёт"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_panel_root_follows_the_panel_at_launch_and_a_lost_path_is_named() {
    let (mut shell, dir, _config) = queries_shell("queries-root");
    // Корень «текущая панель»: запрос бежит по панели на момент запуска.
    run_search(&mut shell, "*.txt");
    shell.search_save_query();
    shell.dialog_type("в панели");
    shell.dialog_choose(Choice::Ok);
    let saved = shell.saved_queries()[0].clone();
    assert_eq!(saved.root, tn_fs::search::Root::Panel);

    // Панель уехала в подкаталог — запрос ищет уже там, а не там, где сохраняли.
    shell.navigate(Side::Left, &dir.join("one"));
    shell.settle_scans();
    let line = shell.saved_queries()[0].line();
    assert!(matches!(shell.saved_query_run(&line), Outcome::Done));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        shell
            .search_state()
            .report
            .as_ref()
            .map(|report| report.hits.len()),
        Some(1),
        "в `one` лежит один файл — запрос пошёл по панели, а не по старому корню"
    );

    // Корень-путь: уехал каталог — это называется, а не превращается в пустой отчёт.
    let mut saved_path = shell.saved_queries()[0].clone();
    saved_path.name = "пропавший".to_string();
    saved_path.root = tn_fs::search::Root::Path(dir.join("nope"));
    shell.saved_queries.push(saved_path);
    let outcome = shell.saved_query_run(&shell.saved_queries[1].line());
    match outcome {
        Outcome::Error(code) => assert!(code.starts_with("no-root:"), "причина названа: {code}"),
        other => panic!("пропавший каталог обязан быть назван, а не проглочен: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_queries_file_does_not_break_the_start_and_is_named() {
    let (mut shell, dir, config) = queries_shell("queries-broken");
    std::fs::write(config.join("queries.json"), "{ это не json").expect("порча файла");
    shell.load_saved_queries();
    assert!(shell.saved_queries().is_empty(), "старт не упал");
    let note = shell.queries_note().unwrap_or_default().to_string();
    assert!(
        note.starts_with("файл запросов не прочитан:"),
        "причина видна: {note}"
    );
    assert!(
        shell.state_json().contains("файл запросов не прочитан"),
        "и в `state` она тоже есть"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_saved_query_is_written_atomically_and_a_duplicate_asks_first() {
    let (mut shell, dir, config) = queries_shell("queries-dup");
    run_search(&mut shell, "*.txt");
    shell.search_save_query();
    shell.dialog_type("логи");
    shell.dialog_choose(Choice::Ok);
    assert_eq!(shell.saved_queries().len(), 1);

    // Второй раз с тем же именем: сначала вопрос, а не тихая замена.
    shell.search_save_query();
    shell.dialog_type("логи");
    assert!(matches!(
        shell.dialog_choose(Choice::Ok),
        Outcome::Question(_)
    ));
    assert_eq!(
        shell.saved_queries().len(),
        1,
        "до ответа файл не тронут: записей по-прежнему одна"
    );
    assert!(matches!(shell.dialog_choose(Choice::Yes), Outcome::Done));
    assert_eq!(
        shell.saved_queries().len(),
        1,
        "замена по имени, а не вторая запись"
    );

    // Файл целиком разбирается: половины в нём не бывает.
    let text = std::fs::read_to_string(config.join("queries.json")).expect("файл запросов");
    assert_eq!(
        tn_fs::search::parse_queries(&text)
            .expect("файл целый")
            .len(),
        1
    );
    let left: Vec<String> = std::fs::read_dir(&config)
        .expect("каталог настроек")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    // Недописанных копий (`.tn-part-*`) не остаётся: публикация атомарна. Старая версия файла
    // при перезаписи сохраняется под узнаваемым `.tn-backup-*` — это чужие данные, и убирать их
    // молча нельзя; их накопление — отдельный вопрос к движку (`docs/GAPS.md`).
    assert!(
        !left.iter().any(|name| name.starts_with(".tn-part-")),
        "недописанных копий нет: {left:?}"
    );
    assert!(left.contains(&"queries.json".to_string()), "{left:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_from_the_list_keeps_a_path_and_a_panel_root_is_refused_there() {
    let (mut shell, dir, _config) = queries_shell("queries-panel");
    panel_with_three(&mut shell);
    // Сохранение из списка: корень — путём, даже если путь совпал с каталогом панели.
    assert!(matches!(shell.search_save_query(), Outcome::Question(_)));
    shell.dialog_type("из списка");
    shell.dialog_choose(Choice::Ok);
    assert_eq!(
        shell.saved_queries()[0].root,
        tn_fs::search::Root::Path(dir.clone()),
        "список — не место: корень сохранён путём"
    );
    // Запрос с корнем «текущая панель», запущенный из списка, отказан по имени.
    let mut saved = shell.saved_queries()[0].clone();
    saved.name = "в панели".to_string();
    saved.root = tn_fs::search::Root::Panel;
    shell.saved_queries.push(saved.clone());
    match shell.saved_query_run(&saved.line()) {
        Outcome::Error(code) => {
            assert!(code.starts_with("panel-is-list"), "искал бы не там: {code}")
        }
        other => panic!("запуск с корнем «текущая панель» из списка обязан отказать: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_keys_of_both_cards_are_bound_by_the_default_map() {
    let map = KeyMap::default_map();
    let binding = |text: &str| map.command_for(&Chord::parse(text).expect("клавиша"));
    assert_eq!(binding("ctrl-shift-p"), Some(Command::SearchToPanel));
    assert_eq!(binding("ctrl-shift-s"), Some(Command::SearchSaveQuery));
    assert_eq!(binding("alt-shift-f7"), Some(Command::SearchQueries));
}
