//! Приёмка рекурсивного удаления (`FM-092`): гарантии, а не функции.
//!
//! Каждый тест отвечает на вопрос «что останется, если...»: ссылка внутри дерева, жёсткая
//! ссылка наружу, недоступный вложенный каталог, отмена посреди обхода. Удаление необратимо,
//! поэтому «удалили больше, чем показали» здесь так же плохо, как «не удалили и сказали, что
//! удалили».

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use tn_fs::ops::{self, CancelToken, Control, DeleteMode};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("tn-delete-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("временный каталог");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Права возвращаем, иначе недоступный каталог не даст убрать за собой.
        let _ = fs::set_permissions(
            &self.path,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        );
        let _ = fs::remove_dir_all(&self.path);
    }
}

use std::os::unix::fs::PermissionsExt;

#[cfg(target_os = "linux")]
#[test]
fn a_symlink_inside_the_tree_is_removed_as_a_link_and_its_target_survives() {
    let temp = TempDir::new("symlink");
    let outside = temp.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("treasure"), b"keep me").unwrap();
    let doomed = temp.join("doomed");
    fs::create_dir_all(&doomed).unwrap();
    std::os::unix::fs::symlink(&outside, doomed.join("link-to-outside")).unwrap();

    let report = ops::remove(
        std::slice::from_ref(&doomed),
        DeleteMode::Permanent,
        &CancelToken::new(),
    )
    .unwrap();

    assert!(!doomed.exists(), "дерево снято: {report:?}");
    assert_eq!(
        fs::read(outside.join("treasure")).unwrap(),
        b"keep me",
        "цель ссылки не тронута"
    );
    assert!(outside.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_deep_tree_is_removed_completely() {
    let temp = TempDir::new("deep");
    let mut deep = temp.join("doomed");
    fs::create_dir_all(&deep).unwrap();
    for level in 0..40 {
        deep = deep.join(format!("l{level}"));
        fs::create_dir(&deep).unwrap();
        fs::write(deep.join("file"), b"x").unwrap();
    }

    let report = ops::remove(
        &[temp.join("doomed")],
        DeleteMode::Permanent,
        &CancelToken::new(),
    )
    .unwrap();

    assert!(!temp.join("doomed").exists(), "{report:?}");
    assert_eq!(report.files, 40, "по файлу на каждом уровне");
    assert_eq!(report.dirs, 41, "сорок вложенных и сам выбранный");
}

#[cfg(target_os = "linux")]
#[test]
fn a_hard_link_inside_the_tree_keeps_the_outside_name_readable() {
    let temp = TempDir::new("hardlink");
    let outside = temp.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let original = outside.join("original");
    fs::write(&original, b"shared").unwrap();
    let doomed = temp.join("doomed");
    fs::create_dir_all(&doomed).unwrap();
    fs::hard_link(&original, doomed.join("second-name")).unwrap();

    ops::remove(
        std::slice::from_ref(&doomed),
        DeleteMode::Permanent,
        &CancelToken::new(),
    )
    .unwrap();

    assert!(!doomed.exists());
    assert_eq!(
        fs::read(&original).unwrap(),
        b"shared",
        "имя снаружи осталось читаемым"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn an_unreadable_subdirectory_stops_the_walk_and_is_named() {
    let temp = TempDir::new("unreadable");
    let doomed = temp.join("doomed");
    let blocked = doomed.join("blocked");
    fs::create_dir_all(&blocked).unwrap();
    fs::write(blocked.join("inside"), b"x").unwrap();
    // Без read-бита каталог нельзя перечислить: 0500 всё ещё был читаемым и не проверял отказ.
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o300)).unwrap();
    match fs::read_dir(&blocked) {
        Ok(_) => {
            // Root/capability DAC_OVERRIDE обходит mode bits; здесь unreadable-сценарий не
            // воспроизводим, поэтому не выдаём такой запуск за проверку отказа доступа.
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755)).unwrap();
            eprintln!("skip: current credentials can read a mode-0300 directory");
            return;
        }
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied),
    }

    let outcome = ops::remove(
        std::slice::from_ref(&doomed),
        DeleteMode::Permanent,
        &CancelToken::new(),
    );

    let staged_root = match outcome {
        Ok(report) => {
            assert_eq!(report.state(), ops::OpState::Partial, "{report:?}");
            assert_eq!(report.possibly_changed, vec![doomed.clone()], "{report:?}");
            assert!(
                report.removed.is_empty(),
                "неполное удаление не выдаётся за удаление: {report:?}"
            );
            assert!(
                report
                    .notes
                    .iter()
                    .any(|note| note.contains("обход не завершён для исходных путей")),
                "{report:?}"
            );
            let prefix = "остаток дерева оставлен в служебном месте: ";
            let note = report
                .notes
                .iter()
                .find(|note| note.starts_with(prefix))
                .expect("путь остатка");
            PathBuf::from(note.strip_prefix(prefix).unwrap())
        }
        Err(error) => panic!(
            "ожидался частичный отчёт, получена ошибка: {}",
            error.wire()
        ),
    };
    assert_eq!(
        staged_root.file_name(),
        Some(std::ffi::OsStr::new("doomed"))
    );
    let staged_blocked = staged_root.join("blocked");
    // Права возвращаем до проверок, чтобы уборка прошла.
    let _ = fs::set_permissions(&staged_blocked, fs::Permissions::from_mode(0o755));
    assert!(
        !doomed.exists(),
        "исходное имя освобождено после переноса: {staged_root:?}"
    );
    assert!(
        staged_blocked.exists(),
        "недоступный каталог назван в карантине: {staged_root:?}"
    );
    assert_eq!(fs::read(staged_blocked.join("inside")).unwrap(), b"x");
}

#[cfg(target_os = "linux")]
#[test]
fn a_cancel_in_the_middle_keeps_the_rest_and_says_so() {
    /// Внешняя проверка и первая запись проходят; следующая проверка отменяет обход.
    struct CancelLater(AtomicUsize);
    impl Control for CancelLater {
        fn is_cancelled(&self) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst) >= 2
        }
    }

    let temp = TempDir::new("cancel");
    let doomed = temp.join("doomed");
    fs::create_dir_all(&doomed).unwrap();
    for index in 0..6 {
        fs::write(doomed.join(format!("f{index}")), b"x").unwrap();
    }

    let control = CancelLater(AtomicUsize::new(0));
    let outcome = ops::remove(
        std::slice::from_ref(&doomed),
        DeleteMode::Permanent,
        &control,
    );

    let report = match outcome {
        Ok(report) => report,
        Err(error) => panic!(
            "ожидался отчёт об отмене после частичной работы: {}",
            error.wire()
        ),
    };
    assert!(report.canceled, "отмена названа: {report:?}");
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("снято вложенных записей: файлов 1")),
        "до отмены ровно одна запись снята и посчитана: {report:?}"
    );
    let prefix = "остаток дерева оставлен в служебном месте: ";
    let note = report
        .notes
        .iter()
        .find(|note| note.starts_with(prefix))
        .expect("путь остатка");
    let staged_root = PathBuf::from(note.strip_prefix(prefix).unwrap());

    assert!(
        !doomed.exists(),
        "исходное имя освобождено; остаток назван: {staged_root:?}"
    );
    assert!(staged_root.exists(), "остаток дерева сохранён в карантине");
    let left = fs::read_dir(&staged_root).unwrap().count();
    assert_eq!(
        left, 5,
        "один из шести файлов снят, пять оставлены: {staged_root:?}"
    );
}
