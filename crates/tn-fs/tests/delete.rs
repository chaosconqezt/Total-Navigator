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
        let path = std::env::temp_dir().join(format!("tn-delete-{tag}-{}-{id}", std::process::id()));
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
        let _ = fs::set_permissions(&self.path, std::os::unix::fs::PermissionsExt::from_mode(0o755));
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

    let report = ops::remove(std::slice::from_ref(&doomed), DeleteMode::Permanent, &CancelToken::new()).unwrap();

    assert!(!doomed.exists(), "дерево снято: {report:?}");
    assert_eq!(fs::read(outside.join("treasure")).unwrap(), b"keep me", "цель ссылки не тронута");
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

    let report = ops::remove(&[temp.join("doomed")], DeleteMode::Permanent, &CancelToken::new()).unwrap();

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

    ops::remove(std::slice::from_ref(&doomed), DeleteMode::Permanent, &CancelToken::new()).unwrap();

    assert!(!doomed.exists());
    assert_eq!(fs::read(&original).unwrap(), b"shared", "имя снаружи осталось читаемым");
}

#[cfg(target_os = "linux")]
#[test]
fn an_unreadable_subdirectory_stops_the_walk_and_is_named() {
    let temp = TempDir::new("unreadable");
    let doomed = temp.join("doomed");
    let blocked = doomed.join("blocked");
    fs::create_dir_all(&blocked).unwrap();
    fs::write(blocked.join("inside"), b"x").unwrap();
    fs::write(doomed.join("free"), b"y").unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o500)).unwrap();

    let outcome = ops::remove(std::slice::from_ref(&doomed), DeleteMode::Permanent, &CancelToken::new());

    // Права возвращаем до проверок, чтобы уборка прошла.
    let _ = fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755));
    let message = match outcome {
        Ok(report) => {
            assert_eq!(report.state(), ops::OpState::Partial, "{report:?}");
            assert_eq!(report.possibly_changed, vec![doomed.clone()], "{report:?}");
            assert!(report.removed.is_empty(), "неполное удаление не выдаётся за удаление: {report:?}");
            let note = report.notes.join("; ");
            assert!(note.contains("осталось на месте"), "{report:?}");
            assert!(note.contains("осталось на месте: ") && note.contains("doomed"), "{report:?}");
            note
        }
        Err(error) => error.wire(),
    };
    assert!(blocked.exists(), "недоступный каталог на месте: {message}");
    assert_eq!(fs::read(blocked.join("inside")).unwrap(), b"x");
}

#[cfg(target_os = "linux")]
#[test]
fn a_cancel_in_the_middle_keeps_the_rest_and_says_so() {
    /// Отменяем на третьей проверке: две успевают пройти, дальше обход встаёт.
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
    let outcome = ops::remove(std::slice::from_ref(&doomed), DeleteMode::Permanent, &control);

    let message = match outcome {
        Ok(report) => {
            assert!(report.canceled, "отмена названа: {report:?}");
            format!("{report:?}")
        }
        Err(error) => {
            assert!(matches!(error, tn_fs::FsError::Canceled), "{error:?}");
            error.wire()
        }
    };
    assert!(doomed.exists(), "каталог остался: {message}");
    let left = fs::read_dir(&doomed).unwrap().count();
    assert!(left > 0, "что-то осталось на месте, а не «всё удалено»: {message}");
}
