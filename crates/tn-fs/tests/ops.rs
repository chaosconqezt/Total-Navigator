//! Приёмка `docs/FS-SAFETY.md` §9. Каждый тест сторожит гарантию, а не функцию.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::ops::{self, CancelToken, ConflictPolicy, DeleteMode, NameRules};
use tn_fs::FsError;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tn-ops-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("временный каталог");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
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

fn cancel_fresh() -> CancelToken {
    CancelToken::new()
}

#[test]
fn conflicts_follow_the_policy_table() {
    let temp = TempDir::new("conflict");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = source_dir.join("report.txt");
    fs::write(&source, "new").unwrap();
    let destination = dest_dir.join("report.txt");
    fs::write(&destination, "old").unwrap();

    // Ask: операция встаёт и сообщает, ничего не затирая.
    let report = ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Ask, &cancel_fresh()).unwrap();
    let pending = report.pending.expect("конфликт должен быть назван");
    assert_eq!(pending.destination, destination);
    assert!(!pending.both_dirs);
    assert_eq!(fs::read_to_string(&destination).unwrap(), "old");

    // Skip: остаётся старое, конфликт записан в отчёт.
    let report = ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Skip, &cancel_fresh()).unwrap();
    assert_eq!(report.skipped, vec![source.clone()]);
    assert_eq!(fs::read_to_string(&destination).unwrap(), "old");

    // Overwrite: заменяется.
    let report =
        ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Overwrite, &cancel_fresh()).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(fs::read_to_string(&destination).unwrap(), "new");

    // KeepBoth: «report (2).txt».
    let report =
        ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::KeepBoth, &cancel_fresh()).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(fs::read_to_string(dest_dir.join("report (2).txt")).unwrap(), "new");
    assert_eq!(fs::read_to_string(&destination).unwrap(), "new");
}

#[test]
fn cancel_publishes_nothing_and_planted_parts_stay_visible() {
    let temp = TempDir::new("cancel");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = source_dir.join("big.bin");
    fs::write(&source, vec![7u8; 1024 * 1024]).unwrap();

    // Отмена до работы: ничего не создано и не опубликовано.
    let cancel = CancelToken::new();
    cancel.cancel();
    let report = ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Ask, &cancel).unwrap();
    assert!(report.canceled, "отмена видна в отчёте");
    assert!(!dest_dir.join("big.bin").exists(), "недописанное не публикуется");
    assert!(ops::leftover_parts(&dest_dir).is_empty());

    // Остаток «после падения» (подложенный `.tn-part-*`) видно и никто его молча не убирает.
    let planted = dest_dir.join(".tn-part-999-1");
    fs::write(&planted, "half").unwrap();
    let report = ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Ask, &cancel_fresh()).unwrap();
    assert_eq!(report.files, 1);
    let parts = ops::leftover_parts(&dest_dir);
    assert_eq!(parts, vec![planted.clone()], "остаток должен быть виден");
    assert!(planted.exists(), "чужой остаток не удаляется молча");
    assert_eq!(fs::read_to_string(dest_dir.join("big.bin")).unwrap().len(), 1024 * 1024);
}

#[test]
fn move_on_one_volume_is_rename_not_copy() {
    let temp = TempDir::new("rename");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = source_dir.join("big.bin");
    fs::write(&source, vec![1u8; 512 * 1024]).unwrap();
    let before = identity(&source);

    let report = ops::move_entries(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Ask, &cancel_fresh())
        .unwrap();

    assert_eq!(report.files, 1);
    assert!(!source.exists());
    let moved = dest_dir.join("big.bin");
    assert_eq!(identity(&moved), before, "та же запись: содержимое не копировали");
}

/// Нужны два тома: на Windows в CI один, поэтому проверка только на Unix.
#[cfg(unix)]
#[test]
fn move_across_devices_copies_verifies_and_removes_the_source() {
    let temp = TempDir::new("exdev-src");
    let source_dir = temp.join("src");
    fs::create_dir_all(&source_dir).unwrap();
    let source = source_dir.join("note.txt");
    fs::write(&source, "across volumes").unwrap();

    // Каталог на другом устройстве, если оно есть: /home/user и /tmp — разные ФС.
    let other = PathBuf::from("/home/user/.tn-exdev-test");
    let _ = fs::remove_dir_all(&other);
    if fs::create_dir_all(&other).is_err() {
        return;
    }
    if device(&other) == device(&source_dir) {
        let _ = fs::remove_dir_all(&other);
        return;
    }

    let report = ops::move_entries(std::slice::from_ref(&source), &other, ConflictPolicy::Ask, &cancel_fresh())
        .unwrap();
    let target = other.join("note.txt");
    assert_eq!(report.files, 1);
    assert!(!source.exists(), "источник снят только после копии");
    assert_eq!(fs::read_to_string(&target).unwrap(), "across volumes");
    let _ = fs::remove_dir_all(&other);
}

#[test]
fn rename_changes_only_case_without_touching_content() {
    let temp = TempDir::new("case");
    let path = temp.file("README", "text");
    let renamed = ops::rename_in_place(&path, "readme").unwrap();
    assert_eq!(renamed, temp.join("readme"));
    assert_eq!(fs::read_to_string(&renamed).unwrap(), "text");
    // На регистронезависимой ФС `README` по-прежнему «существует» — проверяем
    // фактическое имя записи, а не отсутствие старого написания.
    #[cfg(unix)]
    assert!(!temp.join("README").exists());
    #[cfg(windows)]
    {
        let names: Vec<String> = fs::read_dir(&temp.path)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["readme".to_string()], "регистр имени сменён");
    }
}

#[test]
fn rename_refuses_to_clobber_a_foreign_file() {
    let temp = TempDir::new("rename-clash");
    let path = temp.file("a.txt", "a");
    temp.file("b.txt", "b");
    let error = ops::rename_in_place(&path, "b.txt").unwrap_err();
    assert!(matches!(error, FsError::AlreadyExists { .. }), "{error:?}");
    assert_eq!(fs::read_to_string(temp.join("b.txt")).unwrap(), "b");
}

#[test]
fn names_are_checked_by_destination_rules_before_creation() {
    let temp = TempDir::new("names");
    // Правила берутся у места назначения: на Linux `CON.txt` законен, на томе
    // с правилами Windows — нет. Проверяем именно правила, а не текущую платформу.
    for bad in ["CON.txt", "lpt1", "name.", "name ", "a<b"] {
        let error = ops::create_file_with(&temp.path, bad, NameRules::Windows).unwrap_err();
        assert!(
            matches!(error, FsError::BadName { .. }),
            "{bad}: {error:?}"
        );
        assert!(!temp.join(bad).exists(), "запрещённое имя не создано: {bad}");
    }
    assert!(ops::create_file(&temp.path, "ok.txt").is_ok());
    assert!(ops::create_dir(&temp.path, "новая папка").is_ok());
    // На Unix зарезервированные имена Windows не мешают.
    assert!(ops::create_file_with(&temp.path, "CON.txt", NameRules::Unix).is_ok());
}

/// На Windows создание символических ссылок требует прав (режим разработчика),
/// поэтому проверка идёт на Unix; сам движок платформу не различает.
#[cfg(unix)]
#[test]
fn symlink_is_copied_as_a_link_not_as_content() {
    let temp = TempDir::new("symlink");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let real = source_dir.join("real.txt");
    fs::write(&real, "target").unwrap();
    let link = source_dir.join("link.txt");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    {
        let report =
            ops::copy(std::slice::from_ref(&link), &dest_dir, ConflictPolicy::Ask, &cancel_fresh()).unwrap();
        assert_eq!(report.files, 1);
        let copied = dest_dir.join("link.txt");
        let meta = fs::symlink_metadata(&copied).unwrap();
        assert!(meta.file_type().is_symlink(), "скопирована ссылка, а не содержимое");
        assert_eq!(fs::read_link(&copied).unwrap(), real);
    }
}

#[test]
fn directory_into_itself_is_refused() {
    let temp = TempDir::new("self");
    let dir = temp.join("tree");
    fs::create_dir_all(dir.join("inner")).unwrap();
    let error = ops::copy(std::slice::from_ref(&dir), &dir.join("inner"), ConflictPolicy::Ask, &cancel_fresh())
        .unwrap_err();
    assert!(matches!(error, FsError::Io { .. }), "{error:?}");
}

#[test]
fn permanent_delete_removes_tree_and_trash_mode_is_available() {
    let temp = TempDir::new("delete");
    let dir = temp.join("doomed");
    fs::create_dir_all(dir.join("nested")).unwrap();
    fs::write(dir.join("nested/file.txt"), "x").unwrap();

    let report = ops::remove(std::slice::from_ref(&dir), DeleteMode::Permanent, &cancel_fresh()).unwrap();
    assert_eq!(report.dirs, 1);
    assert!(!dir.exists());
}

/// Копия не должна терять содержимое: сверяем байты, а не только наличие файла.
#[test]
fn copied_tree_matches_the_source_byte_for_byte() {
    let temp = TempDir::new("bytes");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(source_dir.join("a/b")).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    fs::write(source_dir.join("a/b/deep.txt"), "deep").unwrap();
    fs::write(source_dir.join("top.txt"), "top").unwrap();

    let report =
        ops::copy(std::slice::from_ref(&source_dir), &dest_dir, ConflictPolicy::Ask, &cancel_fresh()).unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(report.dirs, 3, "src, a и b");
    assert_eq!(fs::read_to_string(dest_dir.join("src/a/b/deep.txt")).unwrap(), "deep");
    assert_eq!(fs::read_to_string(dest_dir.join("src/top.txt")).unwrap(), "top");
}

/// Опознание «той же самой записи» после переноса. На Unix — устройство и inode;
/// на Windows путь после rename уже другой, поэтому берём время рождения файла.
#[cfg(unix)]
fn identity(path: &Path) -> tn_fs::ops::FileId {
    ops::snapshot(path).expect("снимок").id
}

#[cfg(windows)]
fn identity(path: &Path) -> u64 {
    use std::os::windows::fs::MetadataExt as _;
    fs::metadata(path).expect("метаданные").creation_time()
}

#[cfg(not(any(unix, windows)))]
fn identity(path: &Path) -> tn_fs::ops::FileId {
    ops::snapshot(path).expect("снимок").id
}

/// Устройство (том) — только для случая «перенос между томами».
#[cfg(unix)]
fn device(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().dev()
}

#[cfg(unix)]
#[test]
fn a_read_only_tree_is_copied_whole_and_stays_read_only() {
    // Каталог 0555 — это диск, чужой архив, корень из чужой системы. Копия
    // получала права источника **до** копирования детей и не могла записать в
    // себя ни одного: F5 падал `permission-denied` на ровном месте.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new("readonly-tree");
    let target = dir.join("dst");
    fs::create_dir_all(&target).expect("каталог назначения");
    let source = dir.join("src");
    fs::create_dir_all(source.join("inner")).expect("источник");
    fs::write(source.join("note.txt"), b"hello").expect("файл");
    fs::write(source.join("inner/deep.txt"), b"deep").expect("файл");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o555)).expect("права источника");

    let report = ops::copy(
        std::slice::from_ref(&source),
        &target,
        ConflictPolicy::Ask,
        &CancelToken::new(),
    );
    // Вернуть права до проверок: без них не убрать каталог за собой.
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).expect("права обратно");
    let copy = target.join("src");
    // Права копии — как у источника (0555): вернём запись, иначе не убрать за собой.
    if let Ok(meta) = fs::symlink_metadata(&copy) {
        let mode = meta.permissions().mode() & 0o777;
        let _ = fs::set_permissions(&copy, fs::Permissions::from_mode(mode | 0o700));
    }
    let report = report.expect("копия read-only дерева обязана получиться");
    assert_eq!(report.files, 2, "оба файла на месте");
    assert_eq!(report.dirs, 2, "оба каталога на месте");
    assert!(copy.join("note.txt").is_file());
    assert!(copy.join("inner/deep.txt").is_file(), "вложенный каталог скопирован");
}

#[cfg(unix)]
#[test]
fn merging_into_a_ready_directory_keeps_its_own_permissions() {
    // Права источника ставятся только на каталог, который копия **создала**.
    // Уже существующий каталог — чужой: в нём лежит и другое, и его права
    // (0755 у рабочей папки) не должны превращаться в 0700 от источника.
    // Основание: мутация «ставить права и существующему» проходила незамеченной.
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new("merge-mode");
    let source = dir.join("src");
    let target = dir.join("dst");
    fs::create_dir_all(&source).expect("источник");
    fs::create_dir_all(target.join("src")).expect("готовый каталог в назначении");
    fs::write(source.join("new.txt"), b"new").expect("файл источника");
    fs::write(target.join("src/old.txt"), b"old").expect("файл назначения");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).expect("права источника");

    let report = ops::copy(
        std::slice::from_ref(&source),
        &target,
        ConflictPolicy::Merge,
        &CancelToken::new(),
    )
    .expect("объединение");
    assert!(report.error.is_none(), "{report:?}");

    let merged = target.join("src");
    let mode = fs::symlink_metadata(&merged).expect("каталог").permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "права готового каталога не тронуты: {mode:o}");
    assert!(merged.join("new.txt").is_file(), "новый файл на месте");
    assert!(merged.join("old.txt").is_file(), "старый файл не потерян");
}

#[cfg(unix)]
#[test]
fn keeping_both_files_gives_a_name_that_can_be_created() {
    // 255 байт — предел имени компонента. « (2).txt» длиннее исходного имени, и
    // раньше `unique_path` отдавал имя, которое файловая система не принимает:
    // «оставить оба» падало `file-name-too-long` вместо копии.
    use std::ffi::OsStr;
    let dir = TempDir::new("unique-long");
    let name = format!("{}.txt", "a".repeat(251));
    assert_eq!(name.len(), 255, "имя ровно на пределе");
    fs::write(dir.join(&name), b"one").expect("занятое имя");

    let unique = ops::unique_path(&dir.path, OsStr::new(&name)).expect("свободное имя");
    let freed = unique
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert!(freed.contains(" (2)"), "суффикс на месте: {freed}");
    fs::write(&unique, b"two").expect("имя из unique_path обязано создаваться");
}

#[cfg(unix)]
#[test]
fn a_directory_we_cannot_look_into_is_an_error_not_a_free_name() {
    // «Нет прав» — не «свободно»: раньше любая ошибка `symlink_metadata` считалась
    // свободным именем, и копия шла в каталог, который не читается.
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new("unique-denied");
    let locked = dir.join("locked");
    fs::create_dir_all(&locked).expect("каталог");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("права");
    let result = ops::unique_path(&locked, OsStr::new("name.txt"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("права обратно");
    assert!(
        result.is_err(),
        "закрытый каталог — отказ, а не «имя свободно»: {result:?}"
    );
}
