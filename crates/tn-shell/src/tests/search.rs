//! Поиск файлов `Alt+F7` — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn search_by_mask_finds_subdirs_and_enter_jumps_to_file() {
    let (mut shell, dir) = search_shell("search-mask");
    assert!(matches!(
        shell.search_start("*.rs;*.toml", "", true),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        shell.search_state().report.as_ref().map(|r| r.count()),
        Some(2),
        "маска видит и подкаталог: a.rs и sub/b.rs"
    );
    // Список попаданий — диалог `Pick`; Enter уводит к файлу в его каталог.
    let items = shell
        .dialog()
        .map(|dialog| dialog.pick_items().to_vec())
        .unwrap_or_default();
    let index = items
        .iter()
        // Отчёт поиска печатает путь как `Path::display`: на Windows это
        // `sub\b.rs`. Проверяем попадание, а не разделитель платформы.
        .position(|item| item.replace('\\', "/").ends_with("sub/b.rs"))
        .expect("попадание в подкаталоге есть в списке");
    for _ in 0..index {
        shell.dialog_pick_step(1);
    }
    assert!(matches!(shell.dialog_choose(Choice::Ok), Outcome::Done));
    assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));
    assert_eq!(
        shell.pane(Side::Left).rows()[shell.pane(Side::Left).cursor()].path(),
        dir.join("sub/b.rs"),
        "курсор встал на найденный файл"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activating_a_search_panel_hit_keeps_focus_until_late_scan_batches_arrive() {
    let dir = work_dir("search-panel-late-focus");
    for index in 0..250 {
        std::fs::write(dir.join(format!("file-{index:03}.txt")), b"x").expect("file");
    }
    let target = dir.join("zzz-target.txt");
    std::fs::write(&target, b"target").expect("target");
    let mut shell = Shell::new(&dir).expect("shell");
    shell.settle_scans();

    assert!(matches!(
        shell.search_start("zzz-target.txt", "", false),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(shell.search_to_panel(), Outcome::Done);
    assert_eq!(shell.dispatch(Command::Activate), Outcome::Done);
    shell.settle_scans();
    assert_eq!(
        shell
            .pane(Side::Left)
            .cursor_entry()
            .map(|entry| entry.path()),
        Some(target.as_path()),
        "попадание в поздней партии остаётся целью фокуса"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_locked_tab_keeps_the_search_panel_when_activation_is_refused() {
    let (mut shell, dir) = search_shell("search-panel-locked");
    assert!(matches!(
        shell.search_start("a.rs", "", false),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(shell.search_to_panel(), Outcome::Done);
    assert_eq!(shell.dispatch(Command::LockTab), Outcome::Done);
    assert_eq!(
        shell.dispatch(Command::Activate),
        Outcome::Error("locked-tab".to_string())
    );
    assert!(
        shell.search_panel[Side::Left.index()].is_some(),
        "поиск не потерян"
    );
    assert_eq!(shell.pane(Side::Left).location(), dir.as_path());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_shallow_stays_in_current_folder() {
    let (mut shell, dir) = search_shell("search-shallow");
    assert!(matches!(
        shell.search_start("*.rs", "", false),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(
        shell.search_state().report.as_ref().map(|r| r.count()),
        Some(1),
        "без подкаталогов только a.rs"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_content_reports_line_and_text() {
    let (mut shell, dir) = search_shell("search-content");
    assert!(matches!(
        shell.search_start("", "needle", true),
        Outcome::Done
    ));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let report = shell.search_state().report.clone().expect("отчёт");
    assert_eq!(report.count(), 2, "c.txt и sub/deep/y.txt");
    let hit = report
        .hits
        .iter()
        .find(|hit| hit.path.ends_with("c.txt"))
        .expect("c.txt");
    assert_eq!(hit.line, Some(2), "номер строки считается с единицы");
    assert!(
        hit.line_text().contains(":2: // needle here"),
        "{}",
        hit.line_text()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_cancel_reports_cancelled_and_keeps_pane() {
    let (mut shell, dir) = search_shell("search-cancel");
    let before = shell.pane(Side::Left).cursor();
    // Пауза очереди делает тест детерминированным: задача ждёт, а не бежит.
    shell.pause_jobs();
    assert!(matches!(
        shell.search_start("*.rs", "", true),
        Outcome::Done
    ));
    let _ = shell.search_cancel();
    shell.resume_jobs();
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let report = shell.search_state().report.clone().expect("отчёт");
    assert!(report.cancelled, "отмена видна в отчёте");
    assert_eq!(
        shell.pane(Side::Left).cursor(),
        before,
        "панель до Enter не меняется"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_form_opens_with_four_fields() {
    let (mut shell, dir) = search_shell("search-form");
    assert!(matches!(shell.search_open(), Outcome::Question(_)));
    let dialog = shell.dialog().expect("форма");
    assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Search);
    assert_eq!(
        dialog.field_labels(),
        tn_core::dialog::SEARCH_FIELD_LABELS,
        "маска, содержимое, подкаталоги, режим шаблона"
    );
    assert_eq!(
        dialog.fields()[3],
        "нет",
        "режим по умолчанию — подстрока, а не выражение"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Режим шаблона — в форме, а не только дверью** (`FM-95`).
///
/// Проверяется то, из-за чего заход начинался: дверь `search regex on` режим включала,
/// а форма `Alt+F7` показывала три поля и включать его не умела. Теперь режим — четвёртое
/// поле: он открывается в том состоянии, что записала дверь, и «Ок» применяет поле,
/// а не прячет его.
#[test]
fn the_search_form_shows_and_applies_the_template_mode() {
    let (mut shell, dir) = search_shell("search-form-regex");
    assert!(matches!(shell.search_regex("on"), Outcome::Done));
    assert_eq!(shell.search_regex_text(), "on");

    assert!(matches!(shell.search_open(), Outcome::Question(_)));
    let dialog = shell.dialog().expect("форма");
    assert_eq!(
        dialog.fields()[3],
        "да",
        "форма открылась с тем режимом, что запомнила дверь"
    );

    // «Ок» читает четвёртое поле и записывает его в состояние — режим не спорит с дверью.
    let _ = shell.dialog_choose(Choice::Ok);
    assert_eq!(
        shell.search_regex_text(),
        "on",
        "запуск из формы сохранил режим из поля"
    );

    // Поле правится как поле: «нет» в четвёртом — подстрока, и это видно в состоянии.
    assert!(matches!(shell.search_regex("off"), Outcome::Done));
    assert!(matches!(shell.search_open(), Outcome::Question(_)));
    let dialog = shell.dialog().expect("форма");
    assert_eq!(dialog.fields()[3], "нет");
    let _ = shell.dialog_choose(Choice::Ok);
    assert_eq!(shell.search_regex_text(), "off");

    // Оба «Ок» поставили обход в очередь: даём ей закончить до удаления каталога,
    // иначе фоновый поток читал бы уже удалённое дерево.
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));
    let _ = std::fs::remove_dir_all(&dir);
}
