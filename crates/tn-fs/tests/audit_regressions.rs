//! Regression coverage for the December 2026 data-safety audit.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    fs,
    path::{Path, PathBuf},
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
    let result = ops::copy(&[src], &f.path("right"), ConflictPolicy::Ask, &control);
    let report = result.expect("остаток и ошибка приходят вместе");
    assert!(matches!(report.error, Some(tn_fs::FsError::AlreadyExists { .. })));
    assert_eq!(report.parts_left.len(), 1, "готовая часть названа в отчёте");
    assert_eq!(fs::read(&report.parts_left[0]).unwrap(), b"source");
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
#[cfg(unix)]
struct EditChildDuringCopy {
    child: PathBuf,
    done: AtomicUsize,
}
#[cfg(unix)]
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
    // Успешная замена убирает резерв прежней версии: рядом с файлом ничего не остаётся.
    let backup = fs::read_dir(f.path("right")).unwrap().flatten().map(|entry| entry.path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(".tn-backup-"));
    assert!(backup.is_none(), "резерв убран: {backup:?}");
    assert!(done.notes.is_empty(), "{:?}", done.notes);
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

    let confirmed = tn_fs::Confirmed {
        path: chosen.clone(),
        shot: shot.clone(),
        tree: None,
    };
    let refused = ops::remove_exact(&[confirmed.clone()], DeleteMode::Permanent, &idle())
    .expect_err("подменённый элемент не удаляется");
    assert_eq!(refused.code(), "element-changed");
    assert_eq!(fs::read(&chosen).unwrap(), b"someone else, longer");

    // То же для корзины: «вернули не то, что удаляли» — такая же потеря.
    let trashed = ops::remove_exact(&[confirmed], DeleteMode::Trash, &idle());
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

    let confirmed: Vec<tn_fs::Confirmed> = [(first.clone(), shots[0].clone()), (second.clone(), shots[1].clone())]
        .into_iter()
        .map(|(path, shot)| tn_fs::Confirmed { path, shot, tree: None })
        .collect();
    let report = ops::remove_exact(&confirmed, DeleteMode::Permanent, &idle())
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

// ---- FM-84: у всех операций один итог -------------------------------------------------

/// Отмена по числу **проверок**, а не файлов: разбиение и склейка отчитываются о каждой части, и
/// `add_file` у них не зовётся — отменять надо там, где спрашивают.
struct CancelOnCheck {
    checks: AtomicUsize,
    limit: usize,
}
impl Control for CancelOnCheck {
    fn is_cancelled(&self) -> bool {
        self.checks.fetch_add(1, Ordering::Relaxed) >= self.limit
    }
    fn add_file(&self) {}
}

#[test]
fn the_four_states_of_an_operation_are_told_apart() {
    // Состояние считается одним местом (`OpReport::state`), и разница между «не сделано ничего» и
    // «часть сделана» видна без чтения полей потребителем.
    let done = tn_fs::OpReport { files: 2, ..Default::default() };
    assert_eq!(done.state(), tn_fs::OpState::Done);

    let canceled = tn_fs::OpReport { files: 1, canceled: true, ..Default::default() };
    assert_eq!(canceled.state(), tn_fs::OpState::Partial);

    let failed = tn_fs::OpReport {
        error: Some(tn_fs::FsError::AlreadyExists { path: PathBuf::from("/x") }),
        ..Default::default()
    };
    assert_eq!(failed.state(), tn_fs::OpState::Failed, "ошибка без сделанного — не «завершено»");

    let partial = tn_fs::OpReport {
        files: 3,
        error: Some(tn_fs::FsError::Io { path: None, message: "диск".to_string() }),
        ..Default::default()
    };
    assert_eq!(partial.state(), tn_fs::OpState::Partial);

    // Остаток на диске — тоже неполный итог, даже если ошибки не было.
    let leftover = tn_fs::OpReport {
        parts_left: vec![PathBuf::from("/x.tn-part-1")],
        ..Default::default()
    };
    assert_eq!(leftover.state(), tn_fs::OpState::Partial);
}

#[test]
fn a_canceled_split_names_the_parts_it_already_made() {
    let f = Fixture::new();
    let source = f.path("left/big.bin");
    fs::write(&source, vec![7u8; 40]).unwrap();
    let control = CancelOnCheck { checks: AtomicUsize::new(0), limit: 1 };
    let report = split::split_file_with(&source, 10, &control);
    assert!(report.canceled, "отмена видна в отчёте");
    assert_eq!(report.created.len(), 1, "готовая часть названа: {:?}", report.created);
    assert!(report.created[0].exists(), "она и правда на диске");
    assert!(report.parts_left.is_empty(), "недописанной части не осталось");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
    assert_eq!(report.summary().as_deref(), Some("canceled, сделано: 1"));
}

#[test]
fn a_split_that_stops_on_a_taken_name_says_nothing_was_done() {
    let f = Fixture::new();
    let source = f.path("left/data.bin");
    fs::write(&source, vec![1u8; 20]).unwrap();
    // Место второй части занято: разбиение встаёт до записи первой.
    fs::write(split::part_path(&source, 2), b"someone else").unwrap();
    let report = split::split_file_with(&source, 10, &idle());
    assert!(report.error.is_some(), "отказ назван");
    assert_eq!(report.items(), 0, "не сделано ничего");
    assert_eq!(report.state(), tn_fs::OpState::Failed);
    assert!(!split::part_path(&source, 1).exists(), "первая часть не создана");
}

#[test]
fn a_canceled_join_names_the_half_made_file() {
    let f = Fixture::new();
    let source = f.path("left/whole.bin");
    fs::write(&source, vec![3u8; 30]).unwrap();
    assert_eq!(split::split_file(&source, 10).unwrap().len(), 3);
    fs::remove_file(&source).unwrap();
    let base = split::base_of_part(&split::part_path(&source, 1)).unwrap();
    let control = CancelOnCheck { checks: AtomicUsize::new(0), limit: 1 };
    let report = split::join_parts_with(&split::part_path(&source, 1), &control);
    assert!(report.canceled, "отмена видна в отчёте");
    assert!(report.created.is_empty(), "целиком файл не собран");
    assert_eq!(report.parts_left, vec![base.clone()], "половина названа по имени");
    assert!(base.exists(), "и она правда на диске");
    assert_eq!(report.state(), tn_fs::OpState::Partial, "остаток без ошибки — неполный итог");
}

// ---- FM-86: отказы по всем операциям --------------------------------------------------

/// Отмена, считающая проверки: удаление спрашивает её на каждом пути.
#[cfg(unix)]
#[test]
fn trash_without_a_usable_trash_refuses_without_a_permanent_delete_fallback() {
    let f = Fixture::new();
    let doomed = f.path("left/kept.txt");
    fs::write(&doomed, b"keep").unwrap();
    // Корзину некуда создать: рядом лежит файл с тем же именем.
    let blocked = f.path("blocked");
    fs::write(&blocked, b"not a dir").unwrap();
    let roots = tn_fs::trashbin::Roots::at(blocked.join("Trash"));

    let outcome = tn_fs::trashbin::put_in(&roots, std::slice::from_ref(&doomed), &idle());

    let message = match outcome {
        Ok(report) => format!("{report:?}"),
        Err(error) => {
            assert_eq!(error.code(), "trash-unavailable", "{error:?}");
            error.wire()
        }
    };
    assert_eq!(fs::read(&doomed).unwrap(), b"keep", "файл на месте: {message}");
}

#[test]
fn a_canceled_permanent_removal_names_what_is_already_gone() {
    let f = Fixture::new();
    let paths: Vec<PathBuf> = (1..=3)
        .map(|index| f.write(&format!("left/gone-{index}.txt"), b"x"))
        .collect();
    let control = CancelOnCheck { checks: AtomicUsize::new(0), limit: 1 };
    let report = ops::remove(&paths, DeleteMode::Permanent, &control).expect("отчёт");
    assert!(report.canceled);
    assert_eq!(report.removed, vec![paths[0].clone()]);
    assert!(paths[1].exists() && paths[2].exists(), "остаток на месте");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

#[test]
fn a_canceled_move_on_one_volume_leaves_the_rest_in_place() {
    let f = Fixture::new();
    let paths: Vec<PathBuf> = (1..=3)
        .map(|index| f.write(&format!("left/move-{index}.txt"), b"x"))
        .collect();
    let right = f.path("right");
    let control = CancelOnCheck { checks: AtomicUsize::new(0), limit: 1 };
    let report = ops::move_entries(&paths, &right, ConflictPolicy::Ask, &control).expect("отчёт");
    assert!(report.canceled, "отмена названа");
    assert_eq!(report.moved.len(), 1, "первый перенесён и назван");
    assert!(right.join("move-1.txt").exists());
    assert!(!paths[0].exists(), "источник первого снят");
    assert!(paths[1].exists() && paths[2].exists(), "остальные лежат на месте");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

/// Отказ **посреди** переноса: второй элемент — FIFO. Операция уже перенесла первый, и отчёт
/// обязан назвать это, а не выглядеть как «ничего не делали».
fn fifo(path: &Path) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

#[test]
fn a_move_that_stops_on_the_second_entry_names_what_already_moved_and_keeps_the_source() {
    // Внешнее изменение посреди переноса: второй источник исчез, пока шёл первый. В пределах тома
    // перенос — `rename`, и FIFO переносится как любой элемент; отказ даёт именно пропавший источник.
    let f = Fixture::new();
    let first = f.write("left/first.txt", b"one");
    let second = f.path("left/vanished.txt");
    fs::write(&second, b"two").unwrap();
    let right = f.path("right");
    // Забираем второй до переноса: между снимком и работой он пропал.
    fs::remove_file(&second).unwrap();
    let report = ops::move_entries(&[first.clone(), second.clone()], &right, ConflictPolicy::Ask, &idle())
        .expect("отчёт, а не голый отказ");
    assert!(report.error.is_some(), "отказ назван");
    assert_eq!(report.moved.len(), 1, "перенесённое названо");
    assert!(right.join("first.txt").exists());
    assert!(!first.exists(), "источник первого снят");
    assert!(
        !right.join("vanished.txt").exists(),
        "в назначении ничего не придумано вместо пропавшего источника"
    );
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

#[test]
fn an_overwrite_that_stops_on_the_second_entry_names_what_was_replaced() {
    let f = Fixture::new();
    let first = f.write("left/replace.txt", b"new");
    let second = f.path("left/pipe");
    if !fifo(&second) {
        eprintln!("mkfifo недоступен: ячейка остаётся непроверенной");
        return;
    }
    let right = f.path("right");
    std::fs::write(right.join("replace.txt"), b"old").expect("старая версия");
    let report = ops::copy(&[first, second], &right, ConflictPolicy::Overwrite, &idle())
        .expect("отчёт, а не голый отказ");
    assert!(report.error.is_some(), "отказ назван");
    assert_eq!(report.overwritten, vec![right.join("replace.txt")], "заменённое названо");
    assert_eq!(std::fs::read(right.join("replace.txt")).unwrap(), b"new");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

#[test]
fn a_join_that_meets_a_directory_where_a_part_should_be_names_the_half_file() {
    let f = Fixture::new();
    let source = f.path("left/whole.bin");
    fs::write(&source, vec![5u8; 30]).unwrap();
    assert_eq!(split::split_file(&source, 10).unwrap().len(), 3);
    fs::remove_file(&source).unwrap();
    // Внешнее изменение: вместо второй части — каталог с тем же именем.
    let second = split::part_path(&source, 2);
    fs::remove_file(&second).unwrap();
    fs::create_dir(&second).unwrap();
    let report = split::join_parts_with(&split::part_path(&source, 1), &idle());
    assert!(report.error.is_some(), "отказ назван");
    assert_eq!(report.created.len(), 0, "целиком файл не собран");
    assert_eq!(report.parts_left, vec![source.clone()], "половина названа по имени");
    assert!(source.exists(), "и она на диске");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

/// Второй том для `EXDEV`: на Linux используем `/dev/shm`, если он доступен и отличается
/// от временного каталога. Имя занимаем эксклюзивно, не удаляя чужие тестовые каталоги.
/// На Windows второго локального тома у этой машины нет, а сетевой диск `M:` не трогаем:
/// запись тестовых каталогов на чужой ресурс — не наше дело. Тесты сами скажут «не проверено».
#[cfg(not(windows))]
fn home_volume(name: &str) -> Option<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let base = if cfg!(target_os = "linux") { "/dev/shm" } else { "/home/user" };
    let dir = PathBuf::from(base).join(format!(".tn-exdev-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let here = fs::metadata(dir.parent()?).ok()?.dev();
        let there = fs::metadata(std::env::temp_dir()).ok()?.dev();
        if here == there {
            let _ = fs::remove_dir_all(&dir);
            return None;
        }
    }
    Some(dir)
}

#[cfg(windows)]
fn home_volume(name: &str) -> Option<PathBuf> {
    let _ = name;
    None
}

#[test]
fn a_move_across_volumes_stops_after_the_first_unfinished_copy() {
    let Some(right) = home_volume("cancel") else {
        eprintln!("второго тома нет: ячейка остаётся непроверенной");
        return;
    };
    let f = Fixture::new();
    let paths: Vec<PathBuf> = (1..=3)
        .map(|index| f.write(&format!("left/across-{index}.txt"), b"x"))
        .collect();
    let control = CancelAfter { files: AtomicUsize::new(0), limit: 1 };
    let report = ops::move_entries(&paths, &right, ConflictPolicy::Ask, &control).expect("отчёт");
    assert_eq!(report.state(), tn_fs::OpState::Partial, "{report:?}");
    assert!(report.summary().unwrap().contains("источник не удалён"));
    assert!(report.moved.is_empty(), "ни один исходник не снят");
    assert!(report.created.contains(&right.join("across-1.txt")));
    assert!(paths.iter().all(|path| path.exists()), "все источники на месте");
    assert!(!right.join("across-2.txt").exists(), "следующий шаг не начинался");
    let _ = fs::remove_dir_all(&right);
}

#[test]
fn a_move_across_volumes_preserves_a_later_pipe_and_the_first_source() {
    let Some(right) = home_volume("pipe") else {
        eprintln!("второго тома нет: ячейка остаётся непроверенной");
        return;
    };
    let f = Fixture::new();
    let first = f.write("left/first.txt", b"one");
    let pipe = f.path("left/pipe");
    if !fifo(&pipe) {
        eprintln!("mkfifo недоступен: ячейка остаётся непроверенной");
        let _ = fs::remove_dir_all(&right);
        return;
    }
    let report = ops::move_entries(&[first.clone(), pipe.clone()], &right, ConflictPolicy::Ask, &idle())
        .expect("отчёт, а не голый отказ");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
    assert!(report.summary().unwrap().contains("источник не удалён"));
    assert!(report.moved.is_empty());
    assert!(report.created.contains(&right.join("first.txt")));
    assert_eq!(fs::read(&first).unwrap(), b"one");
    assert_eq!(fs::read(right.join("first.txt")).unwrap(), b"one");
    assert!(pipe.exists(), "второй источник не тронут");
    let _ = fs::remove_dir_all(&right);
}

#[test]
fn a_move_across_volumes_asks_before_taking_an_occupied_name() {
    // Занятое имя на другом томе — вопрос, а не тихая замена: источник остаётся, чужое цело.
    // Источник обязан остаться — иначе одна из версий теряется молча.
    let Some(right) = home_volume("dest-changed") else {
        eprintln!("второго тома нет: ячейка остаётся непроверенной");
        return;
    };
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"ours");
    std::fs::write(right.join("note.txt"), b"theirs, much longer").expect("чужое в назначении");
    let report = ops::move_entries(&[source.clone()], &right, ConflictPolicy::Ask, &idle())
        .expect("отчёт");
    // Политика «спросить»: имя занято — вопрос, а не замена.
    assert!(report.pending.is_some(), "конфликт назван, а не решён молча");
    assert!(source.exists(), "источник на месте");
    assert_eq!(fs::read(right.join("note.txt")).unwrap(), b"theirs, much longer");
    let _ = fs::remove_dir_all(&right);
}

#[test]
fn a_join_that_meets_a_special_file_on_the_way_names_the_half_file() {
    // Ошибка посередине склейки: вторая часть — FIFO. `File::open` на нём заблокировал бы поток
    // навсегда, поэтому проверка типа идёт до открытия; собранная половина при этом названа.
    let f = Fixture::new();
    let source = f.path("left/whole.bin");
    fs::write(&source, vec![6u8; 30]).unwrap();
    assert_eq!(split::split_file(&source, 10).unwrap().len(), 3);
    fs::remove_file(&source).unwrap();
    let second = split::part_path(&source, 2);
    fs::remove_file(&second).unwrap();
    if !fifo(&second) {
        eprintln!("mkfifo недоступен: ячейка остаётся непроверенной");
        return;
    }
    let report = split::join_parts_with(&split::part_path(&source, 1), &idle());
    assert!(report.error.is_some(), "отказ назван");
    assert!(report.created.is_empty(), "целиком файл не собран");
    assert_eq!(report.parts_left, vec![source.clone()], "половина названа по имени");
    assert_eq!(report.state(), tn_fs::OpState::Partial);
}

// ---- FM-54: ссылка — запись, а не её цель ---------------------------------------------

#[cfg(unix)]
#[test]
fn two_links_to_one_target_are_two_records() {
    // №1: идентичность ссылки — сама запись. Прежде ею была цель, и две разные ссылки на один файл
    // считались «одним элементом»: копия молча пропускала элемент, переименование затирало чужое имя.
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let target = f.write("right/real.txt", b"payload");
    let source = f.path("left/one");
    symlink(&target, &source).unwrap();
    let occupied = f.path("left/other");
    symlink(&target, &occupied).unwrap();

    // Копия в каталог, где уже есть **другая** ссылка на ту же цель: вопрос, а не «тот же элемент».
    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("копия");
    assert!(report.skipped.is_empty(), "«тот же элемент» — это была ошибка: {report:?}");

    // Переименование на имя другой ссылки: `AlreadyExists`, а не тихая замена.
    let attempt = ops::rename_in_place(&source, "other");
    assert!(
        matches!(attempt, Err(tn_fs::FsError::AlreadyExists { .. })),
        "переименование не должно затирать соседнюю запись: {attempt:?}"
    );
    assert!(source.exists(), "источник на месте");
    assert!(
        fs::symlink_metadata(&occupied).is_ok_and(|meta| meta.is_symlink()),
        "соседняя ссылка на месте"
    );
}

#[cfg(unix)]
#[test]
fn a_link_that_cannot_be_published_does_not_cost_the_destination() {
    // №2: ссылка публикуется как файл — сначала целиком под временным именем, потом на место.
    // Прежний порядок снимал назначение **до** создания ссылки, и отказ (на Windows — всегда,
    // на Unix — `EPERM`, `ENOSPC`, длинный путь) оставлял человека без файла, который он не удалял.
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let real = f.write("right/real.txt", b"keep me");
    let source = f.path("left/link");
    symlink(&real, &source).unwrap();
    // Назначение — каталог: ссылка поверх него не встанет, и каталог обязан остаться.
    let destination = f.path("right/link");
    fs::create_dir(&destination).unwrap();

    let report = ops::copy(&[source], &f.path("right"), ConflictPolicy::Overwrite, &idle());
    let message = match report {
        Ok(report) => format!("{report:?}"),
        Err(error) => error.wire(),
    };
    assert!(!message.is_empty(), "отказ назван отчётом или ошибкой");
    assert!(destination.is_dir(), "назначение не тронуто: {message}");
    assert_eq!(fs::read(&real).unwrap(), b"keep me", "цель ссылки не тронута");
    let leftovers: Vec<String> = fs::read_dir(f.path("right"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".tn-part-"))
        .collect();
    assert!(leftovers.is_empty(), "временное имя убрано: {leftovers:?}");
}

#[cfg(unix)]
#[test]
fn changing_a_links_permissions_never_touches_its_target() {
    // №3: у ссылки прав нет. «Только чтение» от выдуманного `0777` давало цели `0555` — с правом на
    // исполнение, которого у неё не было.
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let real = f.write("right/real.bin", b"data");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
    let link = f.path("left/link.bin");
    symlink(&real, &link).unwrap();

    assert_eq!(tn_fs::link::permissions(&link), None, "у записи нет своих прав");
    let attempt = tn_fs::link::set_permissions(&link, tn_fs::Perms { mode: 0o555 });
    assert!(
        matches!(attempt, Err(tn_fs::FsError::SymlinkAttributes { .. })),
        "ожидали отказ symlink-attributes, получили {attempt:?}"
    );
    let mode = fs::metadata(&real).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644, "права цели не изменились");
}

#[cfg(unix)]
#[test]
fn content_search_does_not_read_through_a_link() {
    // №4: за ссылкой может быть файл вне корня поиска — читать его в чужом дереве нельзя.
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let outside = f.write("right/outside.txt", b"unique-needle-42\n");
    symlink(&outside, f.path("left/escape.txt")).unwrap();

    let query = tn_fs::search::SearchQuery::new(f.path("left"), "*")
        .with_content("unique-needle-42");
    let report = tn_fs::search::search(&query, &idle());
    assert!(
        report.hits.is_empty(),
        "ссылка наружу не даёт попаданий по содержимому: {:?}",
        report.hits
    );
}

// ---- FM-72: сборка частей ------------------------------------------------------------

#[test]
fn the_part_number_is_a_field_not_exactly_three_digits() {
    // №1: `part_path` печатает `.1000` (ширина — минимум), а разбор знал ровно три цифры: хвост за
    // `.999` для него не существовал.
    let base = PathBuf::from("/tmp/data.bin");
    for (index, expect) in [(1usize, true), (999, true), (1000, true), (10000, true), (12345, true)] {
        let part = split::part_path(&base, index);
        assert!(expect);
        assert_eq!(split::part_index(&part), Some(index), "{} → {:?}", part.display(), index);
        assert_eq!(split::base_of_part(&part).as_deref(), Some(base.as_path()));
    }
    // Не число — не часть: две цифры это уже не номер части (`.01` — не часть).
    assert_eq!(split::part_index(&PathBuf::from("/tmp/data.bin.01")), None);
    assert_eq!(split::part_index(&PathBuf::from("/tmp/data.bin.abc")), None);
}

#[test]
fn a_series_past_the_thousandth_part_still_checks_its_gap() {
    // №1: `.999` нет, `.1000` есть — ряд порван, и это видно.
    let f = Fixture::new();
    let base = f.path("left/big.bin");
    // `.001`, `.002`, потом сразу `.1000`: пропуск посреди ряда, и старая проверка дыр его не
    // видела — `.1000` для разбора «три цифры» не был частью вовсе, и сборка кончалась на `.002`.
    fs::write(split::part_path(&base, 1), b"one").unwrap();
    fs::write(split::part_path(&base, 2), b"two").unwrap();
    fs::write(split::part_path(&base, 1000), b"tail").unwrap();

    let report = split::join_parts_with(&split::part_path(&base, 1), &idle());
    let text = report.error.as_ref().map(|error| error.wire()).unwrap_or_default();
    assert!(text.starts_with("missing-part"), "{text}");
    assert!(report.created.is_empty(), "файл под финальным именем не создан");
    assert!(!base.exists(), "и половины не осталось");
}

#[test]
fn a_part_that_vanished_after_the_check_stops_the_join() {
    // №2: часть пропала — отказ с номером, а не «готово» с усечённым файлом.
    let f = Fixture::new();
    let base = f.path("left/whole.bin");
    fs::write(&base, vec![9u8; 30]).unwrap();
    assert_eq!(split::split_file(&base, 10).unwrap().len(), 3);
    fs::remove_file(&base).unwrap();
    fs::remove_file(split::part_path(&base, 2)).unwrap();
    fs::write(split::part_path(&base, 3), vec![9u8; 10]).unwrap();

    let report = split::join_parts_with(&split::part_path(&base, 1), &idle());
    let text = report.error.as_ref().map(|error| error.wire()).unwrap_or_default();
    assert!(text.contains("missing-part"), "{text}");
    assert!(!base.exists(), "усечённого файла под финальным именем не появилось");
}

#[test]
fn a_pipe_as_the_first_part_is_refused_before_opening() {
    // №3: канал без писателя заблокировал бы поток навсегда — отказ **до** открытия.
    let f = Fixture::new();
    let base = f.path("left/whole.bin");
    let first = split::part_path(&base, 1);
    if !fifo(&first) {
        eprintln!("mkfifo недоступен: ячейка остаётся непроверенной");
        return;
    }
    let report = split::join_parts_with(&first, &idle());
    let text = report.error.as_ref().map(|error| error.wire()).unwrap_or_default();
    assert!(text.starts_with("special-file"), "{text}");
    assert!(!base.exists(), "файл под финальным именем не создан");
}

#[test]
fn a_joined_file_is_never_declared_complete_without_proof() {
    // №5: длина файла неизвестна — код не может знать, что ряд был длиннее. Это не повод говорить
    // «готово» без оговорки.
    let f = Fixture::new();
    let base = f.path("left/whole.bin");
    fs::write(&base, vec![4u8; 30]).unwrap();
    assert_eq!(split::split_file(&base, 10).unwrap().len(), 3);
    // Последняя часть «потерялась» — ряд из двух частей выглядит целым.
    fs::remove_file(split::part_path(&base, 3)).unwrap();
    fs::remove_file(&base).unwrap();

    let report = split::join_parts_with(&split::part_path(&base, 1), &idle());
    assert!(report.error.is_none(), "сборка закончилась: {:?}", report.error);
    assert_eq!(report.state(), tn_fs::OpState::Done);
    let note = report.notes.first().unwrap_or_else(|| panic!("оговорка есть: {report:?}"));
    assert!(note.contains("полнота"), "{note}");
    assert!(note.contains("2"), "число частей названо: {note}");
    assert_eq!(report.summary().as_deref(), Some(note.as_str()), "оговорка видна в итоге");
}

// ---- аудит 03.12: промежутки, которые прежние тесты не проверяли -----------------------

#[test]
fn a_destination_replaced_during_the_copy_is_not_overwritten_at_publication() {
    // №1: сверка «тот ли элемент» стояла **до** копирования во временное имя, а публикация шла уже
    // после записи. Назначение, заменённое за это время, уходило в резерв и удалялось.
    // Здесь копия источника идёт через хук: `IntroduceTarget` подменяет цель на первом файле.
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"ours");
    let target = f.write("right/note.txt", b"old");
    let seen = ops::snapshot(&target).expect("снимок назначения");
    let control = IntroduceTarget {
        target: target.clone(),
        contents: b"replaced during the copy, and longer",
        done: AtomicUsize::new(0),
    };

    let report = ops::copy_seen(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &control,
        Some(&seen),
    );
    let message = match report {
        Ok(report) => format!("{report:?}"),
        Err(error) => error.wire(),
    };
    assert_eq!(
        fs::read(&target).unwrap(),
        b"replaced during the copy, and longer",
        "файл, появившийся во время копирования, не заменён: {message}"
    );
}

#[test]
fn a_root_that_appeared_during_the_copy_is_a_question_not_a_silent_merge() {
    // №3: каталог появился, пока мы сверяли. Прежде копия писала внутрь него молча — в чужое
    // дерево, которого человек не видел.
    let f = Fixture::new();
    let source = f.path("left/tree");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file.txt"), b"payload").unwrap();
    // Назначение уже занято чужим каталогом — это и есть «появился во время работы».
    let foreign = f.path("right/tree");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("theirs.txt"), b"not ours").unwrap();

    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("вопрос, а не тишина");
    assert!(report.pending.is_some(), "вопрос задан: {report:?}");
    assert!(!foreign.join("file.txt").exists(), "внутрь чужого каталога ничего не легло");
    assert_eq!(fs::read(foreign.join("theirs.txt")).unwrap(), b"not ours");
}

#[test]
fn a_created_root_is_not_reported_as_a_merge() {
    // №4: свежесозданный корень попадал и в `created`, и в `merged` — второе было неправдой.
    let f = Fixture::new();
    let source = f.path("left/fresh");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), b"a").unwrap();

    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Ask,
        &idle(),
    )
    .expect("копия");
    let root = f.path("right/fresh");
    assert!(report.created.contains(&root), "корень назван своим: {report:?}");
    assert!(
        !report.merged.contains(&root),
        "созданный нами корень — не «объединение с чужим»: {report:?}"
    );
}

#[test]
fn a_replacement_that_never_happened_is_not_reported() {
    // №5: «перезаписано» писалось до публикации. Отмена посреди записи оставляла старый файл целым,
    // а отчёт уже объявлял его потерянным.
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"new content, longer");
    let target = f.write("right/note.txt", b"old");
    let control = CancelOnCheck { checks: AtomicUsize::new(0), limit: 2 };
    let report = ops::copy(
        std::slice::from_ref(&source),
        &f.path("right"),
        ConflictPolicy::Overwrite,
        &control,
    )
    .expect("отчёт");

    assert!(report.canceled || report.error.is_some(), "работа встала: {report:?}");
    assert_eq!(fs::read(&target).unwrap(), b"old", "старый файл цел");
    assert!(
        report.overwritten.is_empty(),
        "перезаписи не было — и в отчёте её нет: {report:?}"
    );
}

#[test]
fn a_tree_snapshot_that_cannot_be_read_leaves_nothing_in_the_destination() {
    // №6: корень назначения создавался **до** снимка дерева источника. Снимок не читался — ошибка
    // уходила через `?`, а пустой каталог в назначении оставался ничей.
    let f = Fixture::new();
    let source = f.path("left/tree");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), b"a").unwrap();
    let right = f.path("right");
    let other = match home_volume("snapshot-order") {
        Some(dir) => dir,
        None => {
            eprintln!("второго тома нет: ячейка остаётся непроверенной");
            return;
        }
    };
    // Содержимое дерева читается, но перечислить его нельзя: каталог без права на чтение списка.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o311)).unwrap();
    }
    let outcome = ops::move_entries(std::slice::from_ref(&source), &other, ConflictPolicy::Ask, &idle());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = right;
    // Отказ — именно от чтения дерева (а не «имя занято» и не «нет места»): иначе тест доказывал бы
    // не порядок шагов, а что-то другое.
    match &outcome {
        Err(error) => assert!(
            error.wire().starts_with("permission-denied"),
            "отказ от снимка дерева: {}",
            error.wire()
        ),
        Ok(_) => {}
    }
    if outcome.is_ok() {
        eprintln!("перечисление удалось: ячейка не воспроизвелась");
        let _ = fs::remove_dir_all(&other);
        return;
    }
    let left_behind: Vec<_> = fs::read_dir(&other)
        .map(|dir| dir.flatten().map(|entry| entry.file_name()).collect())
        .unwrap_or_default();
    assert!(
        left_behind.is_empty(),
        "в назначении не осталось пустого каталога: {left_behind:?}"
    );
    let _ = fs::remove_dir_all(&other);
}

#[test]
fn a_file_inside_a_directory_that_appeared_after_the_question_saves_the_whole_directory() {
    // №9: подтверждение удаления сверяло только корень. Файл, созданный во вложенном каталоге,
    // метаданные корня не меняет — и `remove_dir_all` уносил его молча.
    let f = Fixture::new();
    let doomed = f.path("left/doomed");
    fs::create_dir_all(doomed.join("nested")).unwrap();
    fs::write(doomed.join("nested/known.txt"), b"known").unwrap();
    let confirmed = tn_fs::confirm(&doomed).expect("подтверждение");
    // Пока человек отвечал, внутри появился новый файл.
    fs::write(doomed.join("nested/appeared.txt"), b"appeared").unwrap();

    let outcome = ops::remove_exact(&[confirmed], DeleteMode::Permanent, &idle());
    let message = match outcome {
        Ok(report) => format!("{report:?}"),
        Err(error) => error.wire(),
    };
    assert!(doomed.exists(), "каталог не удалён: {message}");
    assert!(doomed.join("nested/appeared.txt").exists(), "новый файл цел: {message}");
}

#[cfg(target_os = "linux")]
#[test]
fn an_unchanged_nonempty_directory_is_removed_with_its_contents() {
    let f = Fixture::new();
    let doomed = f.path("left/doomed");
    fs::create_dir_all(doomed.join("nested")).unwrap();
    fs::write(doomed.join("nested/known.txt"), b"known").unwrap();
    let confirmed = tn_fs::confirm(&doomed).expect("подтверждение");
    let report = ops::remove_exact(&[confirmed], DeleteMode::Permanent, &idle()).expect("удаление");
    assert!(!doomed.exists(), "дерево снято: {report:?}");
    assert!(report.possibly_changed.is_empty(), "{report:?}");
}

/// Правка источника **с восстановлением времени изменения**: метаданные такие же, байты другие.
struct EditKeepingStamp {
    target: PathBuf,
    contents: &'static [u8],
    done: AtomicUsize,
}
impl Control for EditKeepingStamp {
    fn is_cancelled(&self) -> bool {
        false
    }
    fn add_bytes(&self, _: u64) {
        if self.done.fetch_add(1, Ordering::Relaxed) == 0 {
            let stamp = fs::metadata(&self.target)
                .and_then(|meta| meta.modified())
                .expect("время источника");
            fs::write(&self.target, self.contents).expect("правка источника");
            let file = fs::OpenOptions::new()
                .write(true)
                .open(&self.target)
                .expect("файл источника");
            file.set_times(fs::FileTimes::new().set_modified(stamp))
                .expect("время возвращено");
        }
    }
}

#[test]
fn a_source_edited_with_its_stamp_restored_is_not_removed_by_a_move() {
    // Аудит к `FM-53`, №2: снимок дерева сравнивает метаданные, а не байты. Правка с восстановленным
    // временем изменения проходила мимо сверки — и источник снимался, унося новую правку.
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"OLD");
    let Some(other) = home_volume("edited-stamp") else {
        eprintln!("второго тома нет: ячейка остаётся непроверенной");
        return;
    };
    let control = EditKeepingStamp {
        target: source.clone(),
        contents: b"NEW",
        done: AtomicUsize::new(0),
    };
    let report = ops::move_entries(
        std::slice::from_ref(&source),
        &other,
        ConflictPolicy::Ask,
        &control,
    )
    .expect("отчёт, а не голый отказ");

    assert!(report.error.is_some(), "расхождение по байтам названо: {report:?}");
    assert!(source.exists(), "источник с правкой не снят");
    assert_eq!(fs::read(&source).unwrap(), b"NEW", "правка цела");
    let _ = fs::remove_dir_all(&other);
}

// ---- аудит 03.12: «Сохранить как…» и смена кодировки --------------------------------

#[test]
fn saving_a_new_file_never_replaces_one_that_appeared_meanwhile() {
    // «Сохранить как…» проверяло имя, а затем звало обычную запись: файл, появившийся между
    // проверкой и записью, считался назначением и заменялся без вопроса.
    let f = Fixture::new();
    let target = f.write("right/taken.txt", b"someone else");
    let error = tn_fs::write_text_file_new(&target, "ours", tn_fs::TextEncoding::Utf8, tn_fs::LineEnding::Lf)
        .expect_err("занятое имя не заменяется");
    assert_eq!(error.code(), "already-exists");
    let temporary = match &error {
        tn_fs::FsError::WithTemporary { temporary, .. } => temporary.clone(),
        other => panic!("ошибка не называет кандидат на остаток: {other:?}"),
    };
    assert!(error.wire().contains(&temporary.display().to_string()));
    assert_eq!(fs::read(&target).unwrap(), b"someone else", "чужой файл цел");
    assert_eq!(fs::read(&temporary).unwrap(), b"ours", "неудачная попытка оставлена для проверки");

    // Новое имя публикуется без замены. Атомарный rename не оставляет ещё одной части;
    // fallback через hard link оставляет её и обязательно называет в предупреждении.
    let fresh = f.path("right/fresh.txt");
    let written = tn_fs::write_text_file_new(&fresh, "fresh", tn_fs::TextEncoding::Utf8, tn_fs::LineEnding::Lf)
        .expect("новый файл");
    assert_eq!(fs::read(&fresh).unwrap(), b"fresh");
    let leftovers: Vec<PathBuf> = fs::read_dir(f.path("right"))
        .unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with(".tn-part-"))
        .collect();
    assert!(leftovers.contains(&temporary), "первый остаток не удалён: {leftovers:?}");
    let new_parts: Vec<_> = leftovers.iter().filter(|path| **path != temporary).collect();
    assert!(new_parts.len() <= 1, "лишние остатки: {new_parts:?}");
    if let Some(part) = new_parts.first() {
        assert_eq!(fs::read(part).unwrap(), b"fresh");
        assert!(written.warnings.iter().any(|warning| warning.contains(&part.display().to_string())), "остаток назван: {:?}", written.warnings);
    } else {
        assert!(written.warnings.is_empty(), "rename не требует предупреждения: {:?}", written.warnings);
    }
}

#[test]
fn switching_to_a_codepage_that_cannot_read_the_bytes_is_refused() {
    // `from_utf8_lossy` превращал байт 0xE9 в `U+FFFD`, и запись вернула бы на диск другие байты.
    let bytes = b"caf\xE9 au lait\n";
    let strict = tn_fs::decode_file_bytes_strict(bytes, tn_fs::TextEncoding::Utf8);
    assert!(strict.is_err(), "невалидный UTF-8 не читается молча: {strict:?}");
    // Один и тот же байт в своей кодировке читается и пишется обратно без потерь.
    let windows = tn_fs::decode_file_bytes_strict(bytes, tn_fs::TextEncoding::Windows1252)
        .expect("1252 читает эти байты");
    assert!(windows.contains('é'), "{windows}");
    // Нечётная длина в UTF-16 — тоже отказ.
    assert!(tn_fs::decode_file_bytes_strict(b"abc", tn_fs::TextEncoding::Utf16Le).is_err());
    // Одиночный суррогат нельзя пропускать только потому, что противоположный порядок
    // трактует те же два байта как обычный BMP-символ.
    assert!(tn_fs::decode_file_bytes_strict(&[0x00, 0xD8], tn_fs::TextEncoding::Utf16Le).is_err());
    assert!(tn_fs::decode_file_bytes_strict(&[0xD8, 0x00], tn_fs::TextEncoding::Utf16Be).is_err());
}

#[test]
fn a_move_by_confirmed_elements_refuses_a_source_that_became_another_file() {
    // Аудит к `FM-89`: очередь носила пути, а не элементы. Пока задача ждала, по тому же пути
    // оказался другой файл — перенос унёс бы его (на одном томе это `rename`, то есть чужой файл
    // уехал бы в назначение, а выбранный человеком остался бы ни с чем).
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"the one I chose");
    let confirmed = vec![tn_fs::confirm(&source).expect("снимок выбора")];
    // Подмена после выбора: другой размер, другое содержимое.
    fs::remove_file(&source).expect("подмена");
    fs::write(&source, b"someone else wrote this").expect("чужой файл");

    let destination = f.path("right");
    let out = ops::move_confirmed(&confirmed, &destination, ConflictPolicy::Ask, &idle());
    let error = out.expect_err("отказ, а не перенос чужого файла");
    assert_eq!(error.code(), "element-changed", "{error:?}");
    assert!(source.exists(), "чужой файл не унесён");
    assert_eq!(fs::read(&source).unwrap(), b"someone else wrote this");
    assert!(
        !destination.join("note.txt").exists(),
        "в назначении ничего не появилось"
    );
}

#[test]
fn a_child_added_inside_a_confirmed_directory_stops_the_move() {
    // Каталог подтверждается деревом, а не корнем: новый файл внутри — тоже расхождение.
    let f = Fixture::new();
    let source = f.path("left/tree");
    fs::create_dir_all(&source).expect("каталог");
    fs::write(source.join("a.txt"), b"a").expect("файл");
    let confirmed = vec![tn_fs::confirm(&source).expect("снимок выбора")];
    fs::write(source.join("b.txt"), b"new one").expect("появился после выбора");

    let destination = f.path("right");
    let out = ops::move_confirmed(&confirmed, &destination, ConflictPolicy::Ask, &idle());
    let error = out.expect_err("отказ");
    assert_eq!(error.code(), "element-changed", "{error:?}");
    assert!(source.join("b.txt").exists(), "новый файл цел");
    assert!(source.join("a.txt").exists(), "старый файл тоже");
}

#[test]
fn a_move_by_confirmed_elements_still_works_when_nothing_changed() {
    // Защита не должна мешать обычному переносу: тот же элемент — перенос идёт.
    let f = Fixture::new();
    let source = f.write("left/note.txt", b"mine");
    let targets = vec![tn_fs::confirm(&source).expect("снимок")];
    let destination = f.path("right");
    let out = ops::move_confirmed(&targets, &destination, ConflictPolicy::Ask, &idle())
        .expect("перенос");
    assert_eq!(out.files, 1);
    assert!(!source.exists(), "источник снят");
    assert_eq!(fs::read(destination.join("note.txt")).unwrap(), b"mine");
}

#[cfg(unix)]
#[test]
fn a_replacement_with_the_same_size_and_stamp_is_still_someone_else_on_unix() {
    // `FM-57`: на Windows идентичность — канонический путь, и файл, подставленный с теми же
    // размером и временем изменения, проверку пройдёт (это названо в карточке как непроверенное).
    // На Unix `dev`+`ino` такую подмену видят: новый файл — новая запись, сколько бы он ни весил и
    // когда бы его ни положили.
    let f = Fixture::new();
    let path = f.write("left/note.txt", b"first version");
    let before = tn_fs::confirm(&path).expect("снимок выбора");
    let stamp = fs::metadata(&path).and_then(|meta| meta.modified()).expect("время");
    fs::remove_file(&path).expect("подмена места");
    fs::write(&path, b"second versio").expect("тот же размер, другие байты");
    let file = fs::OpenOptions::new().write(true).open(&path).expect("файл");
    file.set_times(fs::FileTimes::new().set_modified(stamp)).expect("время возвращено");
    assert_eq!(
        fs::metadata(&path).expect("метаданные").len(),
        13,
        "размер совпадает со снятым"
    );
    let now = tn_fs::confirm(&path).expect("снимок сейчас");
    assert!(
        !before.shot.same_element(&now.shot),
        "на Unix подмена видна по inode, а не по размеру и времени"
    );
}
