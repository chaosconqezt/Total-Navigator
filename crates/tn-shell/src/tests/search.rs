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
fn search_form_opens_with_three_fields() {
    let (mut shell, dir) = search_shell("search-form");
    assert!(matches!(shell.search_open(), Outcome::Question(_)));
    let dialog = shell.dialog().expect("форма");
    assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Search);
    assert_eq!(
        dialog.field_labels(),
        tn_core::dialog::SEARCH_FIELD_LABELS,
        "маска, содержимое, подкаталоги"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
