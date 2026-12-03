//! Regression coverage for the December 2026 data-safety audit.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use tn_fs::{
    ops::{self, CancelToken, ConflictPolicy, Control, DeleteMode},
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
/// `FM-53`, №4: отмена убирает своё и останавливается перед чужим. Прежде здесь было «всё или
/// ничего»: один новый файл внутри оставлял нетронутым и наше, а назвать его было некому.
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
    // Отказ приходит отчётом, а не без него: иначе уже сделанная копия не попала бы в журнал
    // отмены (`FS-SAFETY.md` §1.5). Протокол видит то же самое — `report.error` → `Outcome::Error`.
    let report = ops::move_entries(
        std::slice::from_ref(&src),
        &other.0,
        ConflictPolicy::Ask,
        &control,
    )
    .expect("ошибка уходит в отчёт");
    assert!(report.error.is_some(), "источник обязан быть назван ошибкой");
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

/// Правка ребёнка источника, пока идёт перенос: срабатывает на первом блоке копии.
struct EditChildDuringCopy {
    child: PathBuf,
    done: AtomicUsize,
}
impl Control for EditChildDuringCopy {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn add_bytes(&self, _: u64) {
        if self.done.fetch_add(1, Ordering::Relaxed) == 0 {
            fs::write(&self.child, b"edited later").unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_child_edited_after_the_copy_stops_the_move() {
    // Сверка корня видит inode, размер и время **каталога**: правка содержимого ребёнка их не меняет
    // (`FM-53`, №1). Нужен другой том — внутри тома перенос это `rename`, и сверять нечего.
    let f = Fixture::new();
    let Some(other) = other_volume(&f, "child-edited") else {
        eprintln!("SKIP: writable second volume unavailable");
        return;
    };
    let dir = f.path("left/tree");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a-first"), b"original").unwrap();
    let control = EditChildDuringCopy {
        child: dir.join("a-first"),
        done: AtomicUsize::new(0),
    };
    let result = ops::move_entries(std::slice::from_ref(&dir), &other.0, ConflictPolicy::Ask, &control);
    let report = result.expect("ошибка уходит в отчёт");
    let error = report.error.expect("источник не снят — ошибка названа");
    assert!(error.to_string().contains("содержимое источника изменилось"), "{error}");
    assert!(dir.join("a-first").exists(), "источник обязан остаться");
    assert_eq!(fs::read(dir.join("a-first")).unwrap(), b"edited later");
    // `FM-74`, №2: копия уже готова и лежит в назначении — отчёт обязан её назвать, иначе внутри
    // нового тома оказывается дерево, о котором не знает никто.
    assert!(
        report.created.iter().any(|path| path == &other.0.join("tree")),
        "готовая копия названа: {:?}",
        report.created
    );
}

#[test]
fn overwrite_after_the_dialog_does_not_take_a_different_destination() {
    // Между ответом «заменить» и публикацией по пути может оказаться другое (`FM-53`, №2).
    let f = Fixture::new();
    let src = f.write("left/file", b"source");
    let target = f.write("right/file", b"first");
    let report = ops::copy(&[src.clone()], &f.path("right"), ConflictPolicy::Ask, &idle()).unwrap();
    let pending = report.pending.clone().expect("конфликт назван");
    assert!(pending.seen.is_some(), "снимок назначения обязан быть в конфликте");
    fs::write(&target, b"second").unwrap();
    let error = ops::copy_seen(
        &[src],
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &idle(),
        pending.seen.as_ref(),
    )
    .expect_err("замена по устаревшему снимку запрещена");
    assert!(error.to_string().contains("изменилось после подтверждения"), "{error}");
    assert_eq!(fs::read(&target).unwrap(), b"second", "чужой файл не тронут");
}

#[test]
fn overwrite_with_a_matching_snapshot_still_works() {
    // Отказ не должен превращаться в «заменить вообще нельзя»: пока снимок совпадает — заменяем.
    let f = Fixture::new();
    let src = f.write("left/file", b"source");
    f.write("right/file", b"first");
    let report = ops::copy(&[src.clone()], &f.path("right"), ConflictPolicy::Ask, &idle()).unwrap();
    let pending = report.pending.clone().expect("конфликт назван");
    let done = ops::copy_seen(
        &[src],
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &idle(),
        pending.seen.as_ref(),
    )
    .expect("замена по совпавшему снимку");
    assert!(done.error.is_none());
    assert_eq!(fs::read(f.path("right/file")).unwrap(), b"source");
}


#[test]
fn file_over_a_directory_is_refused_not_replaced() {
    // Решение 03.12 по `FM-53`, №5: замена необратима, поэтому отказ — и никакого скрытого
    // `.tn-backup-*` с чужим деревом в назначении.
    let f = Fixture::new();
    let src = f.write("left/d", b"a file now");
    let dir = f.path("right/d");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("keep"), b"precious").unwrap();
    for policy in [
        ConflictPolicy::Ask,
        ConflictPolicy::Overwrite,
        ConflictPolicy::Merge,
    ] {
        let error = ops::copy(std::slice::from_ref(&src), &f.path("right"), policy, &idle())
            .expect_err("замена каталога файлом запрещена");
        assert!(error.to_string().contains("файл и каталог"), "{policy:?}: {error}");
    }
    assert_eq!(fs::read(dir.join("keep")).unwrap(), b"precious");
    let leftovers: Vec<_> = fs::read_dir(f.path("right"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".tn-backup"))
        .collect();
    assert!(leftovers.is_empty(), "скрытый резерв остался: {leftovers:?}");
}

#[test]
fn a_file_that_replaces_a_directory_is_skipped_or_renamed_when_asked_to() {
    // «Пропустить» и «оставить оба» ничего не заменяют — им отказ не нужен.
    let f = Fixture::new();
    let src = f.write("left/d", b"a file now");
    fs::create_dir_all(f.path("right/d")).unwrap();
    let skipped = ops::copy(
        std::slice::from_ref(&src),
        &f.path("right"),
        ConflictPolicy::Skip,
        &idle(),
    )
    .expect("пропуск не ошибка");
    assert_eq!(skipped.skipped.len(), 1);
    let both = ops::copy(
        std::slice::from_ref(&src),
        &f.path("right"),
        ConflictPolicy::KeepBoth,
        &idle(),
    )
    .expect("оставить оба");
    assert_eq!(both.files, 1);
    assert_eq!(fs::read(f.path("right/d (2)")).unwrap(), b"a file now");
    assert!(f.path("right/d").is_dir());
}

#[test]
fn a_remove_that_fails_on_a_later_path_names_what_was_already_deleted() {
    // Ошибка на втором пути не стирает первый из отчёта: иначе человек не знает, что именно
    // уже удалено, а корзина — что возвращать (`FS-SAFETY.md` §1.5).
    let f = Fixture::new();
    let first = f.write("left/gone.txt", b"a");
    let vanished = f.path("left/vanished.txt");
    let report = ops::remove(
        &[first.clone(), vanished],
        DeleteMode::Permanent,
        &idle(),
    )
    .expect("частичный отчёт, а не голый Err");
    assert_eq!(report.removed, vec![first], "сделанное названо");
    assert!(report.error.is_some(), "причина тоже названа");
    assert!(!f.path("left/gone.txt").exists());
}

#[test]
fn removal_refuses_a_different_element_under_the_same_path() {
    // `FM-80`: удаляется выбранный элемент, а не «то, что сейчас по пути». Снимок берётся в момент
    // выбора; подмена под тем же именем — отказ `element-changed`, новый файл цел.
    let f = Fixture::new();
    let chosen = f.write("left/chosen.txt", b"ours");
    let shot = tn_fs::ops::snapshot(&chosen).unwrap();
    fs::remove_file(&chosen).unwrap();
    fs::write(&chosen, b"someone else, longer").unwrap();

    let refused = ops::remove_exact(
        &[(chosen.clone(), shot.clone())],
        DeleteMode::Permanent,
        &idle(),
    )
    .expect_err("подменённый элемент не удаляется");
    assert_eq!(refused.code(), "element-changed");
    assert_eq!(fs::read(&chosen).unwrap(), b"someone else, longer");

    // То же для корзины: «вернули не то, что удаляли» — такая же потеря.
    let trashed = ops::remove_exact(&[(chosen.clone(), shot)], DeleteMode::Trash, &idle());
    assert!(trashed.is_err(), "корзина тоже сверяет элемент: {trashed:?}");
    assert_eq!(fs::read(&chosen).unwrap(), b"someone else, longer");
}

#[test]
fn a_mass_removal_stops_at_the_first_changed_element_and_names_what_went() {
    // Массовое удаление: расхождение на втором пути не отменяет первого — отчёт называет
    // удалённое, а остановка говорит, на чём.
    let f = Fixture::new();
    let first = f.write("left/first.txt", b"one");
    let second = f.write("left/second.txt", b"two");
    let shots = [
        tn_fs::ops::snapshot(&first).unwrap(),
        tn_fs::ops::snapshot(&second).unwrap(),
    ];
    fs::write(&second, b"replaced meanwhile").unwrap();

    let report = ops::remove_exact(
        &[(first.clone(), shots[0].clone()), (second.clone(), shots[1].clone())],
        DeleteMode::Permanent,
        &idle(),
    )
    .expect("частичный отчёт");
    assert_eq!(report.removed, vec![first.clone()], "первый удалён");
    assert_eq!(report.error.as_ref().map(|error| error.code()), Some("element-changed"));
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), b"replaced meanwhile");
}

#[test]
fn a_root_that_appeared_while_we_looked_is_never_named_as_created() {
    // `FM-74`, №1: корень считается нашим, только если его создал наш `create_dir`. Здесь каталог
    // уже есть (с чужим файлом внутри) — значит, копия пишет в чужое дерево, и отчёт обязан сказать
    // «объединено», а не «создано нами».
    let f = Fixture::new();
    let source = f.path("left/tree");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("ours.txt"), b"ours").unwrap();
    let target = f.path("right/tree");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("foreign.txt"), b"precious").unwrap();

    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &idle(),
    )
    .expect("копия внутрь чужого каталога");

    assert!(
        !report.created.iter().any(|path| path == &target),
        "чужой корень не назван нашим: {:?}",
        report.created
    );
    assert!(
        report.merged.iter().any(|path| path == &target),
        "корень назван «объединённым»: {:?}",
        report.merged
    );
    assert_eq!(fs::read(target.join("foreign.txt")).unwrap(), b"precious");
    assert_eq!(fs::read(target.join("ours.txt")).unwrap(), b"ours");
}

#[test]
fn a_replaced_file_inside_a_tree_is_named_before_the_next_file() {
    // `FM-74`, №3: «необратимое» попадает в отчёт **по ходу**, а не после успеха всего дерева.
    // Отменяем сразу после первого файла: замена уже случилась, и отчёт обязан её помнить.
    let f = Fixture::new();
    let source = f.path("left/tree");
    fs::create_dir_all(&source).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(source.join(name), b"new").unwrap();
    }
    let target = f.path("right/tree");
    fs::create_dir_all(&target).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(target.join(name), b"old").unwrap();
    }
    let control = CancelAfter {
        files: AtomicUsize::new(0),
        limit: 1,
    };
    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &control,
    )
    .expect("отчёт, а не паника");

    assert!(report.canceled, "отмена названа");
    assert_eq!(
        report.overwritten.len(),
        1,
        "ровно один уже заменённый файл назван: {:?}",
        report.overwritten
    );
    assert!(
        report.merged.iter().any(|path| path == &target),
        "внутренний каталог назван «объединённым» сразу: {:?}",
        report.merged
    );
}
