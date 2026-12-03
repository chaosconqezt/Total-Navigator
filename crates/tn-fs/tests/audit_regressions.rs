//! Regression coverage for the December 2026 data-safety audit.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use tn_fs::{
    ops::{self, CancelToken, ConflictPolicy, Control, DeleteMode, UndoPlan},
    split,
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "tn-audit-regression-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("left")).unwrap();
        fs::create_dir_all(path.join("right")).unwrap();
        Self(path)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn idle() -> CancelToken {
    CancelToken::new()
}

#[test]
fn split_checks_all_known_outputs_before_writing_anything() {
    let f = Fixture::new();
    let src = f.write("left/file", b"ABCD");
    let old = f.write("left/file.002", b"precious");
    assert!(split::split_file(&src, 2).is_err());
    assert!(!f.path("left/file.001").exists());
    assert_eq!(fs::read(old).unwrap(), b"precious");
}
#[test]
fn split_does_not_touch_a_preexisting_unused_tail() {
    let f = Fixture::new();
    let src = f.write("left/file", b"ABCD");
    let tail = f.write("left/file.003", b"precious");
    assert_eq!(split::split_file(&src, 2).unwrap().len(), 2);
    assert_eq!(fs::read(tail).unwrap(), b"precious");
}
#[test]
fn join_never_replaces_an_existing_output() {
    let f = Fixture::new();
    let old = f.write("left/file", b"precious");
    let first = f.write("left/file.001", b"ABCD");
    assert!(split::join_parts(&first).is_err());
    assert_eq!(fs::read(old).unwrap(), b"precious");
}
#[test]
fn undo_refuses_a_directory_with_new_foreign_content() {
    let f = Fixture::new();
    f.write("left/tree/own", b"ours");
    let report = ops::copy(
        &[f.path("left/tree")],
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .unwrap();
    let plan = UndoPlan::from_report("copy", &report, false);
    let foreign = f.write("right/tree/new", b"not part of copy");
    assert!(!ops::undo(&plan, &idle()).unwrap().is_clean());
    assert_eq!(fs::read(foreign).unwrap(), b"not part of copy");
    assert!(f.path("right/tree/own").exists());
}
#[test]
fn untouched_directory_copy_can_still_be_undone() {
    let f = Fixture::new();
    f.write("left/tree/deep/own", b"ours");
    let report = ops::copy(
        &[f.path("left/tree")],
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .unwrap();
    let plan = UndoPlan::from_report("copy", &report, false);
    assert!(ops::undo(&plan, &idle()).unwrap().is_clean());
    assert!(!f.path("right/tree").exists());
}
#[test]
fn undo_move_merge_never_takes_preexisting_destination_files() {
    let f = Fixture::new();
    f.write("left/tree/own", b"ours");
    let foreign = f.write("right/tree/foreign", b"theirs");
    let report = ops::move_entries(
        &[f.path("left/tree")],
        &f.path("right"),
        ConflictPolicy::Merge,
        &idle(),
    )
    .unwrap();
    let plan = UndoPlan::from_report("move", &report, false);
    assert!(!plan.is_complete());
    assert!(!ops::undo(&plan, &idle()).unwrap().is_clean());
    assert_eq!(fs::read(foreign).unwrap(), b"theirs");
}
#[test]
fn merge_nested_file_collision_is_refused_without_replacing_bytes() {
    let f = Fixture::new();
    f.write("left/tree/deep/same", b"new");
    let old = f.write("right/tree/deep/same", b"precious");
    assert!(
        ops::copy(
            &[f.path("left/tree")],
            &f.path("right"),
            ConflictPolicy::Merge,
            &idle()
        )
        .is_err()
    );
    assert_eq!(fs::read(old).unwrap(), b"precious");
}
#[test]
fn move_overwrite_never_claims_a_complete_undo() {
    let f = Fixture::new();
    let src = f.write("left/file", b"new");
    f.write("right/file", b"old");
    let report =
        ops::move_entries(&[src], &f.path("right"), ConflictPolicy::Overwrite, &idle()).unwrap();
    assert!(!UndoPlan::from_report("move", &report, false).is_complete());
}
#[test]
fn merged_plans_keep_overwrite_accounting() {
    let f = Fixture::new();
    let mut first = UndoPlan::from_report("copy", &ops::OpReport::default(), false);
    let report = ops::OpReport {
        overwritten: vec![f.path("old")],
        ..Default::default()
    };
    first.merge(UndoPlan::from_report("copy", &report, false));
    assert!(!first.is_complete());
}
#[test]
fn partial_copy_keeps_completed_items_and_the_error() {
    let f = Fixture::new();
    let src = f.write("left/a", b"ours");
    let report = ops::copy(
        &[src, f.path("left/missing")],
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .unwrap();
    assert!(report.error.is_some());
    assert_eq!(report.created.len(), 1);
    assert!(
        ops::undo(&UndoPlan::from_report("copy", &report, false), &idle())
            .unwrap()
            .is_clean()
    );
    assert!(!f.path("right/a").exists());
}
/// Отмена после `files` опубликованных файлов: детерминированно, без гонок на времени.
struct CancelAfter {
    files: AtomicUsize,
    limit: usize,
}
impl Control for CancelAfter {
    fn is_cancelled(&self) -> bool {
        self.files.load(Ordering::Relaxed) >= self.limit
    }
    fn add_file(&self) {
        self.files.fetch_add(1, Ordering::Relaxed);
    }
}
#[test]
fn canceled_directory_copy_is_undone_whole() {
    let f = Fixture::new();
    for name in ["a", "b", "c", "d"] {
        f.write(&format!("left/tree/{name}"), b"bytes");
    }
    let target = f.path("right/tree");
    let control = CancelAfter {
        files: AtomicUsize::new(0),
        limit: 2,
    };
    let report = ops::copy(
        &[f.path("left/tree")],
        &f.path("right"),
        ConflictPolicy::Ask,
        &control,
    )
    .unwrap();
    assert!(report.canceled, "копирование прервано");
    assert_eq!(
        report.created,
        vec![target.clone()],
        "созданный каталог назван в отчёте — иначе отмена его не найдёт"
    );
    let mut copied: Vec<String> = fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    copied.sort();
    assert_eq!(copied.len(), 2, "прервались на середине дерева: {copied:?}");
    let undo = ops::undo(&UndoPlan::from_report("copy", &report, false), &idle()).unwrap();
    assert!(undo.is_clean(), "отмена прошла без отказов: {:?}", undo.failed);
    assert!(!target.exists(), "частичное дерево убрано целиком");
}

#[test]
fn remove_keeps_what_was_already_deleted_when_a_later_path_fails() {
    let f = Fixture::new();
    let first = f.write("left/first.txt", b"one");
    let second = f.write("left/second.txt", b"two");
    let report = ops::remove(
        &[first.clone(), f.path("left/missing.txt"), second.clone()],
        DeleteMode::Permanent,
        &idle(),
    )
    .expect("отчёт приходит вместе с ошибкой, а не вместо неё");
    assert!(report.error.is_some(), "ошибка названа в отчёте");
    assert_eq!(report.removed, vec![first.clone()], "удалённое перечислено");
    assert_eq!(report.files, 1);
    assert!(second.exists(), "до второго пути очередь не дошла");
    let undo = ops::undo(&UndoPlan::from_report("delete", &report, false), &idle()).unwrap();
    assert!(!undo.is_clean(), "окончательное удаление не вернуть — и это сказано");
    assert!(undo.failed.iter().any(|(path, _)| *path == first));
}

#[test]
fn remove_with_no_completed_path_still_fails_outright() {
    let f = Fixture::new();
    let error = ops::remove(&[f.path("left/missing.txt")], DeleteMode::Permanent, &idle())
        .expect_err("ничего не сделано — голый отказ");
    assert!(matches!(error, tn_fs::FsError::NotFound { .. }));
}

#[test]
fn sfv_keeps_the_entire_filename_before_the_last_crc_token() {
    let entries = tn_fs::parse_sfv("my important file.txt CBF43926\nCBF43926 another file.txt");
    assert_eq!(entries[0].name, "my important file.txt");
    assert_eq!(entries[1].name, "another file.txt");
}
#[test]
fn malformed_utf16_is_not_silently_loaded_as_editable_text() {
    let f = Fixture::new();
    let file = f.write("left/file", &[0xff, 0xfe, 0x41, 0, 0x5a]);
    assert!(tn_fs::read_text_file(&file, 1024).is_err());
    assert_eq!(fs::read(file).unwrap(), [0xff, 0xfe, 0x41, 0, 0x5a]);
}

struct IntroduceTarget {
    target: PathBuf,
    contents: &'static [u8],
    done: AtomicUsize,
}
impl Control for IntroduceTarget {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn add_bytes(&self, _: u64) {
        if self.done.fetch_add(1, Ordering::Relaxed) == 0 {
            fs::write(&self.target, self.contents).unwrap();
        }
    }
}
#[test]
fn ask_publication_does_not_overwrite_a_file_created_during_copy() {
    let f = Fixture::new();
    let src = f.write("left/file", b"source");
    let target = f.path("right/file");
    let control = IntroduceTarget {
        target: target.clone(),
        contents: b"foreign",
        done: AtomicUsize::new(0),
    };
    assert!(ops::copy(&[src], &f.path("right"), ConflictPolicy::Ask, &control).is_err());
    assert_eq!(fs::read(target).unwrap(), b"foreign");
}

#[cfg(unix)]
#[test]
fn editor_preserves_private_permissions_and_follows_the_document_symlink() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let real = f.write("left/real", b"secret");
    let link = f.path("left/link");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&real, &link).unwrap();
    tn_fs::write_text_file(
        &link,
        "edited",
        tn_fs::TextEncoding::Utf8,
        tn_fs::LineEnding::Lf,
    )
    .unwrap();
    assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&real).unwrap(), b"edited");
    assert_eq!(
        fs::metadata(real).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
#[cfg(unix)]
#[test]
fn copying_a_private_directory_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.write("left/tree/file", b"secret");
    fs::set_permissions(f.path("left/tree"), fs::Permissions::from_mode(0o700)).unwrap();
    ops::copy(
        &[f.path("left/tree")],
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(f.path("right/tree"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}
#[cfg(unix)]
#[test]
fn directory_symlinks_are_navigable_but_not_recursively_walked() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.write("right/tree/file", b"x");
    symlink(f.path("right/tree"), f.path("left/link")).unwrap();
    assert!(
        tn_fs::scan_dir(&f.path("left"))
            .unwrap()
            .iter()
            .any(|e| e.display() == "link" && e.is_dir())
    );
}

#[test]
fn already_canceled_undo_does_not_report_success() {
    let f = Fixture::new();
    let src = f.write("left/a", b"a");
    let report = ops::copy(&[src], &f.path("right"), ConflictPolicy::Ask, &idle()).unwrap();
    let plan = UndoPlan::from_report("copy", &report, false);
    let cancel = idle();
    cancel.cancel();
    assert!(!ops::undo(&plan, &cancel).unwrap().is_clean());
    assert!(f.path("right/a").exists());
}

#[cfg(target_os = "linux")]
fn other_volume(f: &Fixture, suffix: &str) -> Option<Fixture> {
    use std::os::unix::fs::MetadataExt;
    if fs::metadata("/dev/shm").ok()?.dev() == fs::metadata(&f.0).ok()?.dev() {
        return None;
    }
    let name = f.0.file_name()?.to_str()?;
    let root = PathBuf::from("/dev/shm").join(format!("{name}-{suffix}"));
    fs::create_dir(&root).ok()?;
    Some(Fixture(root))
}

#[cfg(target_os = "linux")]
#[test]
fn cross_device_move_can_be_undone() {
    let f = Fixture::new();
    let Some(other) = other_volume(&f, "undo") else {
        eprintln!("SKIP: writable second volume unavailable");
        return;
    };
    let src = f.write("left/file", b"keep");
    let report = ops::move_entries(
        std::slice::from_ref(&src),
        &other.0,
        ConflictPolicy::Ask,
        &idle(),
    )
    .unwrap();
    let plan = UndoPlan::from_report("move", &report, false);
    assert!(ops::undo(&plan, &idle()).unwrap().is_clean());
    assert_eq!(fs::read(src).unwrap(), b"keep");
    assert!(!other.path("file").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn cross_device_move_keeps_a_source_changed_after_copying() {
    let f = Fixture::new();
    let Some(other) = other_volume(&f, "changed") else {
        eprintln!("SKIP: writable second volume unavailable");
        return;
    };
    let src = f.write("left/file", b"OLD");
    let control = IntroduceTarget {
        target: src.clone(),
        contents: b"foreign",
        done: AtomicUsize::new(0),
    };
    assert!(
        ops::move_entries(
            std::slice::from_ref(&src),
            &other.0,
            ConflictPolicy::Ask,
            &control
        )
        .is_err()
    );
    // Source was replaced while copying: it must be kept, not deleted.
    assert_eq!(fs::read(src).unwrap(), b"foreign");
}

#[cfg(unix)]
#[test]
fn copy_does_not_write_through_a_symlink_squatting_on_the_part_name() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let src = f.write("left/file", b"payload");
    let victim = f.write("right/victim", b"untouched");
    // Предсказуемое имя прежней реализации; новая не должна по нему писать.
    let squat = f.path(&format!("right/.tn-part-{}-0", std::process::id()));
    let _ = fs::remove_file(&squat);
    symlink(&victim, &squat).unwrap();
    ops::copy(&[src], &f.path("right"), ConflictPolicy::Ask, &idle()).unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(fs::read(f.path("right/file")).unwrap(), b"payload");
}
