//! Приёмка системной корзины (`FM-92`): корзина проверяется на своём каталоге, настоящая
//! домашняя не трогается — иначе прогон выбрасывал бы файлы разработчика.

#![cfg(unix)]

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::ops::{self, CancelToken, DeleteMode};
use tn_fs::trashbin::{self, Roots};
use tn_fs::FsError;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tn-trash-{tag}-{}-{id}", std::process::id()));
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
        let _ = fs::set_permissions(&self.path, std::os::unix::fs::PermissionsExt::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.path);
    }
}

use std::os::unix::fs::PermissionsExt;

/// Корзина и файлы — в одном временном каталоге, то есть на одном томе.
fn setup(tag: &str) -> (TempDir, Roots) {
    let temp = TempDir::new(tag);
    let roots = Roots::at(temp.join("Trash"));
    (temp, roots)
}

fn record(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join("info").join(format!("{name}.trashinfo"))).expect("запись корзины")
}

#[test]
fn a_file_goes_to_the_trash_with_its_record() {
    let (temp, roots) = setup("file");
    let file = temp.join("report.txt");
    fs::write(&file, b"data").unwrap();

    let report = trashbin::put_in(&roots, &[file.clone()], &CancelToken::new()).unwrap();

    assert!(!file.exists(), "файл уехал: {report:?}");
    assert_eq!(report.moved.len(), 1);
    assert_eq!(fs::read(temp.join("Trash/files/report.txt")).unwrap(), b"data");
    let info = record(&temp.join("Trash"), "report.txt");
    assert!(info.starts_with("[Trash Info]\n"), "{info}");
    assert!(info.contains("Path=/tmp/") || info.contains("Path=/"), "абсолютный путь: {info}");
    assert!(info.contains(".trashinfo") == false, "в записи только путь: {info}");
    assert_eq!(report.state(), ops::OpState::Done);
}

#[test]
fn the_same_name_twice_gets_a_numbered_second_name() {
    let (temp, roots) = setup("twice");
    let first = temp.join("a/note.txt");
    let second = temp.join("b/note.txt");
    for path in [&first, &second] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, path.to_string_lossy().as_bytes()).unwrap();
    }

    trashbin::put_in(&roots, &[first.clone()], &CancelToken::new()).unwrap();
    trashbin::put_in(&roots, &[second.clone()], &CancelToken::new()).unwrap();

    assert!(!first.exists() && !second.exists());
    assert_eq!(fs::read(temp.join("Trash/files/note.txt")).unwrap(), first.to_string_lossy().as_bytes());
    assert_eq!(fs::read(temp.join("Trash/files/note.txt.2")).unwrap(), second.to_string_lossy().as_bytes());
    assert!(temp.join("Trash/info/note.txt.2.trashinfo").exists());
}

#[test]
fn a_directory_goes_whole_and_a_symlink_goes_as_a_link() {
    let (temp, roots) = setup("tree");
    let target = temp.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("inside"), b"keep").unwrap();
    let doomed = temp.join("doomed");
    fs::create_dir_all(doomed.join("nested")).unwrap();
    fs::write(doomed.join("nested/file"), b"x").unwrap();
    std::os::unix::fs::symlink(&target, doomed.join("link")).unwrap();

    trashbin::put_in(&roots, &[doomed.clone()], &CancelToken::new()).unwrap();

    assert!(!doomed.exists());
    assert_eq!(fs::read(temp.join("Trash/files/doomed/nested/file")).unwrap(), b"x");
    assert!(fs::symlink_metadata(temp.join("Trash/files/doomed/link")).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(target.join("inside")).unwrap(), b"keep", "цель ссылки не тронута");
}

#[test]
fn the_record_holds_an_escaped_path_and_a_local_date() {
    let (temp, roots) = setup("escape");
    let file = temp.join("с пробелом #1.txt");
    fs::write(&file, b"x").unwrap();

    trashbin::put_in(&roots, &[file.clone()], &CancelToken::new()).unwrap();

    let info = record(&temp.join("Trash"), "с пробелом #1.txt");
    assert!(info.contains("%20"), "пробел закодирован: {info}");
    assert!(info.contains("%23"), "решётка закодирована: {info}");
    let date = info
        .lines()
        .find_map(|line| line.strip_prefix("DeletionDate="))
        .expect("дата");
    assert_eq!(date.len(), 19, "YYYY-MM-DDThh:mm:ss: {date}");
    assert!(date.as_bytes()[4] == b'-' && date.as_bytes()[10] == b'T' && date.as_bytes()[13] == b':');
}

#[test]
fn a_trash_that_is_a_symlink_is_refused() {
    let (temp, roots) = setup("symlink-trash");
    let elsewhere = temp.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &roots.home).unwrap();
    let file = temp.join("victim.txt");
    fs::write(&file, b"x").unwrap();

    let error = trashbin::put_in(&roots, &[file.clone()], &CancelToken::new()).unwrap_err();

    assert!(matches!(error, FsError::TrashUnavailable { .. }), "{error:?}");
    assert_eq!(fs::read(&file).unwrap(), b"x", "файл остался на месте");
    assert!(!elsewhere.join("files").exists());
}

#[test]
fn a_path_inside_a_trash_is_not_trashed_again() {
    let (temp, roots) = setup("nested");
    fs::create_dir_all(&temp.path).unwrap();
    let inside = temp.join(".Trash-1000/old.txt");
    fs::create_dir_all(inside.parent().unwrap()).unwrap();
    fs::write(&inside, b"x").unwrap();

    let error = trashbin::put_in(&roots, &[inside.clone()], &CancelToken::new()).unwrap_err();

    assert!(matches!(error, FsError::TrashUnavailable { .. }), "{error:?}");
    assert!(inside.exists());
}

#[test]
fn a_failed_move_leaves_no_record_behind() {
    let (temp, roots) = setup("rollback");
    let file = temp.join("victim.txt");
    fs::write(&file, b"x").unwrap();
    // Корзина есть, но каталог files недоступен на запись: перенос обязан отказать.
    let files = temp.join("Trash/files");
    fs::create_dir_all(&files).unwrap();
    fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();

    let outcome = trashbin::put_in(&roots, &[file.clone()], &CancelToken::new());
    fs::set_permissions(&files, fs::Permissions::from_mode(0o700)).unwrap();

    let message = match outcome {
        Ok(report) => {
            assert_eq!(report.state(), ops::OpState::Partial, "{report:?}");
            format!("{report:?}")
        }
        Err(error) => error.wire(),
    };
    assert_eq!(fs::read(&file).unwrap(), b"x", "файл на месте: {message}");
    let left = fs::read_dir(temp.join("Trash/info")).map(|dir| dir.count()).unwrap_or(0);
    assert_eq!(left, 0, "запись .trashinfo убрана за собой: {message}");
}

#[test]
fn a_replaced_element_is_not_trashed() {
    let (temp, roots) = setup("replaced");
    let file = temp.join("chosen.txt");
    fs::write(&file, b"chosen").unwrap();
    let confirmed = tn_fs::confirm(&file).unwrap();
    std::fs::rename(&file, temp.join("saved.txt")).unwrap();
    fs::write(&file, b"foreign").unwrap();

    let error = trashbin::put_exact_in(&roots, &[confirmed], &CancelToken::new()).unwrap_err();

    assert!(matches!(error, FsError::ElementChanged { .. }), "{error:?}");
    assert_eq!(fs::read(&file).unwrap(), b"foreign", "чужой файл не тронут");
    assert!(!temp.join("Trash/files").exists());
}

#[test]
fn the_operation_reports_where_the_file_went() {
    let (temp, roots) = setup("report");
    let file = temp.join("gone.txt");
    fs::write(&file, b"12").unwrap();
    let report = trashbin::put_in(&roots, &[file.clone()], &CancelToken::new()).unwrap();
    let (from, to) = report.moved.first().cloned().expect("перенос назван");
    assert_eq!(from, file);
    assert_eq!(to, temp.join("Trash/files/gone.txt"));
    assert_eq!(report.files, 1);
    assert_eq!(report.bytes, 2);
    assert!(report.removed.is_empty(), "в корзину — не «удалено безвозвратно»");
    assert_eq!(ops::remove_exact(&[], DeleteMode::Trash, &CancelToken::new()).unwrap().items(), 0);
}

#[test]
fn the_home_trash_comes_from_the_environment_rule() {
    let env = |name: &str| match name {
        "XDG_DATA_HOME" => Some("/data".into()),
        "HOME" => Some("/home/tn".into()),
        _ => None,
    };
    assert_eq!(Roots::from_lookup(env).unwrap().home, PathBuf::from("/data/Trash"));

    // Относительный `XDG_DATA_HOME` спецификация велит игнорировать.
    let relative = |name: &str| match name {
        "XDG_DATA_HOME" => Some("relative".into()),
        "HOME" => Some("/home/tn".into()),
        _ => None,
    };
    assert_eq!(
        Roots::from_lookup(relative).unwrap().home,
        PathBuf::from("/home/tn/.local/share/Trash")
    );

    let none = |_: &str| None;
    assert!(matches!(Roots::from_lookup(none), Err(FsError::TrashUnavailable { .. })));
}

#[test]
fn availability_says_yes_without_creating_anything() {
    let (temp, roots) = setup("availability");
    let file = temp.join("f.txt");
    fs::write(&file, b"x").unwrap();

    trashbin::availability_in(&roots, &[file.clone()]).unwrap();

    assert!(!roots.home.exists(), "проверка не создаёт корзину");
    assert!(file.exists());
}
