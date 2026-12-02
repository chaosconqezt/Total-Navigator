//! Отмена операций: что вернулось, что убралось и что вернуть нельзя.
//!
//! Правило, которое здесь сторожится: **отмена делает ровно обратное отчёту**.
//! Не «примерно то же», а то же: перенесённое возвращается на прежнее место,
//! созданное убирается, удалённое в корзину достаётся из корзины, а то, что
//! вернуть нельзя (окончательное удаление, «объединить», перезапись), называется
//! причиной, а не молчанием.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use tn_fs::ops::{self, CancelToken, ConflictPolicy, DeleteMode, UndoPlan};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tn-undo-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("временный каталог");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.join(name);
        fs::create_dir_all(&path).expect("каталог");
        path
    }

    fn file(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("каталог файла");
        }
        fs::write(&path, contents).expect("запись файла");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Контрол без отмены: отмена здесь проверяется отдельным тестом.
fn idle() -> CancelToken {
    CancelToken::new()
}

#[test]
fn a_copy_is_undone_by_removing_exactly_what_it_created() {
    let temp = TempDir::new("copy");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    temp.file("source/a.txt", "aaa");
    temp.file("source/nested/b.txt", "bbb");

    let report = ops::copy(
        &[source.join("a.txt"), source.join("nested")],
        &destination,
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("копия");
    assert_eq!(report.created.len(), 2, "создано два элемента: {:?}", report.created);
    assert!(destination.join("a.txt").exists());
    assert!(destination.join("nested/b.txt").exists());

    let plan = UndoPlan::from_report("copy", &report, false);
    assert!(plan.is_complete(), "копию в пустое место отменить можно целиком");

    let undone = ops::undo(&plan, &idle()).expect("отмена");
    assert!(undone.is_clean(), "{:?}", undone.failed);
    assert_eq!(undone.removed, 2);
    assert!(!destination.join("a.txt").exists(), "созданный файл убран");
    assert!(!destination.join("nested").exists(), "созданный каталог убран целиком");
    assert!(source.join("a.txt").exists(), "источник не тронут");
    assert!(source.join("nested/b.txt").exists(), "источник не тронут");
}

#[test]
fn a_move_is_undone_by_putting_things_back_where_they_were() {
    let temp = TempDir::new("move");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    temp.file("source/a.txt", "aaa");
    let from = source.join("a.txt");

    let report = ops::move_entries(
        std::slice::from_ref(&from),
        &destination,
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("перенос");
    assert_eq!(report.moved.len(), 1, "{:?}", report.moved);
    assert!(!from.exists(), "после переноса источника нет");

    let plan = UndoPlan::from_report("move", &report, false);
    let undone = ops::undo(&plan, &idle()).expect("отмена");
    assert!(undone.is_clean(), "{:?}", undone.failed);
    assert_eq!(undone.restored, 1);
    assert_eq!(fs::read_to_string(&from).expect("файл вернулся"), "aaa");
    assert!(!destination.join("a.txt").exists(), "на новом месте пусто");
}

/// Отмена переноса не трогает каталог, в который успели положить чужое.
///
/// `UndoPlan` запоминает снимок каждого каталога-результата (`guards`), и отмена
/// сверяет его с диском — иначе возврат «поверх» чужой работы унёс бы её с собой.
/// Основание: мутация «проверку снимка выключить» на переносе проходила незамеченной
/// (для созданного каталога тест был, для перенесённого — нет).
#[test]
fn undoing_a_move_refuses_a_destination_that_gained_foreign_content() {
    let temp = TempDir::new("move-guard");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    temp.file("source/sub/a.txt", "aaa");
    let from = source.join("sub");

    let report = ops::move_entries(
        std::slice::from_ref(&from),
        &destination,
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("перенос");
    assert_eq!(report.moved.len(), 1, "{:?}", report.moved);
    let moved_to = destination.join("sub");

    // План снимается сразу после операции — так делает и приложение.
    let plan = UndoPlan::from_report("move", &report, false);

    // Кто-то положил в перенесённый каталог свой файл уже после этого.
    temp.file("destination/sub/foreign.txt", "чужое");

    let undone = ops::undo(&plan, &idle()).expect("отмена не падает");
    assert!(
        !undone.is_clean(),
        "отмена обязана назвать причину, а не вернуть вслепую: {undone:?}"
    );
    assert!(
        moved_to.join("foreign.txt").exists(),
        "чужой файл на месте — его не унесли"
    );
    assert!(!from.exists(), "и обратно перенесённое не вернулось");
}

#[test]
fn a_trashed_file_comes_back_from_the_trash() {
    let temp = TempDir::new("trash");
    let dir = temp.dir("work");
    let path = temp.file("work/gone.txt", "content");

    let report = ops::remove(std::slice::from_ref(&path), DeleteMode::Trash, &idle())
        .expect("в корзину");
    assert_eq!(report.removed, vec![path.clone()]);
    assert!(!path.exists(), "файла на месте нет");

    let plan = UndoPlan::from_report("delete", &report, true);
    assert!(plan.is_complete());
    let undone = ops::undo(&plan, &idle()).expect("отмена");
    assert!(undone.is_clean(), "{:?}", undone.failed);
    assert_eq!(fs::read_to_string(&path).expect("файл вернулся"), "content");
    assert!(dir.exists(), "каталог на месте");
}

#[test]
fn a_permanent_delete_is_named_as_irreversible_instead_of_pretended() {
    let temp = TempDir::new("permanent");
    let path = temp.file("gone.txt", "content");

    let report = ops::remove(std::slice::from_ref(&path), DeleteMode::Permanent, &idle())
        .expect("окончательное удаление");
    let plan = UndoPlan::from_report("delete", &report, false);
    assert!(!plan.is_complete(), "окончательное удаление отменить нельзя");

    let undone = ops::undo(&plan, &idle()).expect("отмена не падает");
    assert!(!undone.is_clean());
    assert!(
        undone.failed.iter().any(|(_, why)| why.contains("окончательно")),
        "причина названа: {:?}",
        undone.failed
    );
    assert!(!path.exists(), "файл не появился из ниоткуда");
}

#[test]
fn a_copy_into_an_existing_directory_is_not_promised_to_be_reversible() {
    let temp = TempDir::new("merge");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    temp.file("source/nested/ours.txt", "ours");
    temp.file("destination/nested/theirs.txt", "theirs");

    let report = ops::copy(
        &[source.join("nested")],
        &destination,
        ConflictPolicy::Merge,
        &idle(),
    )
    .expect("объединение");
    assert_eq!(report.merged.len(), 1, "заливка в чужой каталог помечена");

    let plan = UndoPlan::from_report("paste", &report, false);
    assert!(!plan.is_complete());
    let undone = ops::undo(&plan, &idle()).expect("отмена не падает");
    assert!(!undone.is_clean());
    assert!(
        undone.failed.iter().any(|(_, why)| why.contains("чужое")),
        "{:?}",
        undone.failed
    );
    assert!(
        destination.join("nested/theirs.txt").exists(),
        "чужой файл не тронут — это и есть причина отказа"
    );
}

#[test]
fn undoing_a_copy_that_someone_already_cleaned_up_reports_instead_of_panicking() {
    let temp = TempDir::new("stale");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    temp.file("source/a.txt", "aaa");

    let report = ops::copy(
        &[source.join("a.txt")],
        &destination,
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("копия");
    let plan = UndoPlan::from_report("copy", &report, false);
    fs::remove_file(destination.join("a.txt")).expect("убрали руками");

    let undone = ops::undo(&plan, &idle()).expect("отмена не падает");
    assert!(!undone.is_clean());
    assert_eq!(undone.failed.len(), 1, "{:?}", undone.failed);
    assert!(undone.failed[0].1.contains("уже нет"), "{:?}", undone.failed);
}

#[test]
fn a_cancelled_undo_stops_where_it_is_and_says_nothing_about_the_rest() {
    let temp = TempDir::new("cancel");
    let source = temp.dir("source");
    let destination = temp.dir("destination");
    for index in 0..4 {
        temp.file(&format!("source/f{index}.txt"), "x");
    }
    let sources: Vec<PathBuf> = (0..4).map(|index| source.join(format!("f{index}.txt"))).collect();

    let report = ops::copy(&sources, &destination, ConflictPolicy::Ask, &idle()).expect("копия");
    let plan = UndoPlan::from_report("copy", &report, false);

    let cancelled = CancelToken::new();
    cancelled.cancel();
    let undone = ops::undo(&plan, &cancelled).expect("отмена");
    assert_eq!(undone.removed, 0, "до первого шага дело не дошло");
    assert!(!destination.join("f0.txt").exists() || undone.removed == 0);
}

#[cfg(unix)]
#[test]
fn a_move_of_a_broken_symlink_is_undone_like_any_other_move() {
    // `Path::exists` идёт по ссылке: у битой символической ссылки он отвечает
    // «нет». Отмена переноса такой ссылки объявляла «уже нет на новом месте» и
    // оставляла её на новом месте навсегда — при живом файле на диске.
    let temp = TempDir::new("broken-link");
    let from = temp.dir("a");
    let to = temp.dir("b");
    let link = from.join("link");
    std::os::unix::fs::symlink(temp.path.join("nowhere"), &link).expect("ссылка в никуда");

    let report = ops::move_entries(std::slice::from_ref(&link), &to, ConflictPolicy::Ask, &idle())
        .expect("перенос");
    let plan = UndoPlan::from_report("move", &report, false);
    let undone = ops::undo(&plan, &idle()).expect("отмена");

    assert_eq!(undone.restored, 1, "ссылка вернулась: {:?}", undone.failed);
    assert!(from.join("link").symlink_metadata().is_ok(), "ссылка в a");
    assert!(
        to.join("link").symlink_metadata().is_err(),
        "в b её больше нет"
    );
}
