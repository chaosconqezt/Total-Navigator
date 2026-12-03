//! Приёмка `docs/FS-SAFETY.md` §9. Каждый тест сторожит гарантию, а не функцию.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::ops::{self, CancelToken, ConflictPolicy, NameRules};
// Окончательное удаление снимается только на Linux (там его механизм), поэтому и импорт там.
#[cfg(target_os = "linux")]
use tn_fs::ops::DeleteMode;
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
fn move_across_devices_keeps_the_source_and_reports_a_partial_copy() {
    let temp = TempDir::new("exdev-src");
    let source_dir = temp.join("src");
    fs::create_dir_all(&source_dir).unwrap();
    let source = source_dir.join("note.txt");
    fs::write(&source, "across volumes").unwrap();

    // На Linux /dev/shm обычно на другом устройстве. Имя занимаем эксклюзивно.
    let base = if cfg!(target_os = "linux") { "/dev/shm" } else { "/home/user" };
    let other = PathBuf::from(base).join(format!(".tn-exdev-test-{}", std::process::id()));
    if fs::create_dir(&other).is_err() {
        eprintln!("SKIP: второй том или уникальное тестовое имя недоступно");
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
    assert_eq!(report.state(), ops::OpState::Partial);
    assert!(report.summary().unwrap().contains("источник не удалён"));
    assert!(report.created.contains(&target));
    assert!(report.moved.is_empty());
    assert_eq!(fs::read_to_string(&source).unwrap(), "across volumes");
    assert_eq!(fs::read_to_string(&target).unwrap(), "across volumes");
    let _ = fs::remove_dir_all(&other);
}

#[test]
fn rename_changes_only_case_without_touching_content() {
    let temp = TempDir::new("case");
    let path = temp.file("README", "text");
    let target = temp.join("readme");
    if target.exists() {
        // На регистронезависимой ФС безопасное изменение регистра пока недоступно.
        assert!(matches!(ops::rename_in_place(&path, "readme"), Err(FsError::AlreadyExists { .. })));
        assert_eq!(fs::read_to_string(&path).unwrap(), "text");
    } else {
        let renamed = ops::rename_in_place(&path, "readme").unwrap();
        assert_eq!(renamed, target);
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "text");
        assert!(!path.exists());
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

#[cfg(target_os = "linux")]
#[test]
fn permanent_delete_removes_a_nonempty_tree_and_an_empty_directory() {
    let temp = TempDir::new("delete");
    let dir = temp.join("doomed");
    fs::create_dir_all(dir.join("nested")).unwrap();
    fs::write(dir.join("nested/file.txt"), "x").unwrap();
    let report = ops::remove(std::slice::from_ref(&dir), DeleteMode::Permanent, &cancel_fresh()).unwrap();
    assert!(!dir.exists(), "дерево снято целиком: {report:?}");
    assert_eq!(report.dirs, 2);
    assert_eq!(report.files, 1);
    let empty = temp.join("empty");
    fs::create_dir(&empty).unwrap();
    let report = ops::remove(std::slice::from_ref(&empty), DeleteMode::Permanent, &cancel_fresh()).unwrap();
    assert_eq!(report.dirs, 1);
    assert!(!empty.exists());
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
fn a_read_only_tree_is_copied_whole_with_private_directory_permissions() {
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
    let report = report.expect("копия read-only дерева обязана получиться");
    assert!(report.error.is_none(), "копирование не должно завершаться ошибкой: {report:?}");
    assert_eq!(fs::symlink_metadata(&copy).unwrap().permissions().mode() & 0o077, 0,
        "каталог не должен открывать содержимое другим пользователям");
    assert!(report.notes.iter().any(|note| note.contains(&copy.display().to_string()) && note.contains("права")),
        "новые права нужно явно назвать: {report:?}");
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

/// `FM-56`, дыра 4: ошибка на середине **переноса** — в отчёте и уехавшее, и ошибка.
/// Для копии и удаления это держалось тестом; для переноса — нет, а именно здесь ошибка означает,
/// что часть файлов уже **не на старом месте**, и отчёт обязан называть и то, и другое.
#[test]
fn a_move_that_fails_in_the_middle_names_what_left_the_source_and_why_it_stopped() {
    let temp = TempDir::new("move-middle");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let first = temp.file("src/a.txt", "first");
    // Второй элемент не переносится: по его имени в назначении лежит **каталог** — файл поверх
    // каталога не кладётся, и это отказ, а не замена (`FS-SAFETY.md` §4).
    let second = temp.file("src/b.txt", "second");
    fs::create_dir_all(dest_dir.join("b.txt")).unwrap();
    fs::write(dest_dir.join("b.txt/keep.txt"), "чужое").unwrap();

    let paths = vec![first.clone(), second.clone()];
    let report = ops::move_entries(&paths, &dest_dir, ConflictPolicy::Overwrite, &cancel_fresh())
        .expect("отчёт, а не отказ");
    assert!(
        report.error.is_some(),
        "ошибка названа: {report:?}"
    );
    assert_eq!(report.moved.len(), 1, "уехал ровно один: {report:?}");
    assert_eq!(report.moved[0].0, first, "назван тот, что уехал");
    assert!(!first.exists(), "первый ушёл с исходного места");
    assert!(dest_dir.join("a.txt").exists(), "первый лежит в назначении");
    assert_eq!(
        report.state(),
        ops::OpState::Partial,
        "часть сделана — «готово» здесь было бы ложью"
    );
    assert!(second.exists(), "второй остался на месте");
    assert_eq!(
        fs::read_to_string(dest_dir.join("b.txt/keep.txt")).unwrap(),
        "чужое",
        "чужой каталог под тем же именем цел"
    );
}

/// `FM-56`, дыра 6: отказ записи **в назначение** (каталог без права записи).
/// Прежде проверялось только чтение источника (`0o000` на источник) — то есть отказ приходил
/// раньше, чем начиналась запись, и «что видно после отказа записи» не проверял никто.
#[cfg(unix)]
#[test]
fn a_copy_into_a_destination_without_write_permission_leaves_the_source_untouched() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        // root проходит сквозь права — сценарий не воспроизводится, и это надо сказать вслух.
        eprintln!("пропуск: под root права 0o000 не останавливают запись");
        return;
    }
    let temp = TempDir::new("dest-readonly");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("locked");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = temp.file("src/note.txt", "важное");
    fs::set_permissions(&dest_dir, fs::Permissions::from_mode(0o500)).unwrap();

    let outcome = ops::copy(std::slice::from_ref(&source), &dest_dir, ConflictPolicy::Ask, &cancel_fresh());
    // Права возвращаем до всех проверок: временный каталог должен убираться.
    fs::set_permissions(&dest_dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Отказ приходит как `Err`: запись не началась вовсе, и отчёта о сделанном нет. Это второй вид
    // «ничего не сделано» рядом с `OpReport { error, .. }` — тот, что бывает после первого шага.
    let error = outcome.expect_err("отказ записи в назначение — ошибка, а не «готово»");
    let named = error.path().map(Path::to_path_buf).unwrap_or_default();
    assert!(
        named.starts_with(&dest_dir),
        "ошибка называет место отказа, а не что попало: {error:?}"
    );
    assert_eq!(
        fs::read_to_string(&source).unwrap(),
        "важное",
        "источник цел байт в байт"
    );
    let names: Vec<String> = fs::read_dir(&dest_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.is_empty(), "в назначении ничего не появилось: {names:?}");
}

/// «Я root?». Отдельной зависимости нет: читаем ответ `id -u` — под root права `0o000` не мешают
/// записи, и сценарий просто не воспроизводится.
#[cfg(unix)]
fn running_as_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "0")
        .unwrap_or(false)
}

/// `FM-56`, дыра 5: настоящее `ENOSPC`. Модель `LowSpace` проверена (`tn-shell`), а честный путь —
/// маленький `tmpfs` — в этой песочнице не монтируется: нет прав суперпользователя. Тест остаётся
/// `#[ignore]` с причиной, чтобы его мог запустить человек на своей машине, а не «зелёным».
#[test]
#[ignore = "нужен tmpfs: `mount -t tmpfs -o size=1M` требует root, а песочница не root (дыра 5 к FM-56)"]
fn filling_a_tiny_volume_reports_no_space_instead_of_half_a_file() {
    let target = std::env::var("TN_TINY_VOLUME")
        .expect("TN_TINY_VOLUME=/точка/маленького/tmpfs — куда писать до заполнения");
    let temp = TempDir::new("enospc");
    let source = temp.file("big.bin", &"x".repeat(4 * 1024 * 1024));
    let report = ops::copy(std::slice::from_ref(&source), Path::new(&target), ConflictPolicy::Ask, &cancel_fresh())
        .expect("отчёт, а не паника");
    assert!(report.error.is_some(), "нехватка места названа: {report:?}");
    assert_eq!(report.files, 0, "половина файла не выдаётся за файл");
}

// ---- Проверка копии после записи (`FM-60`) ------------------------------------------------

/// `Control`, который на N-м блоке портит уже записанную часть: обрезает её или меняет в ней
/// байт. Так изображается порча без mock-файловой системы — и без единого приватного хука.
struct Damaging {
    dir: PathBuf,
    at_block: usize,
    tick: std::sync::atomic::AtomicUsize,
    /// `true` — обрезать часть, `false` — испортить байт, не меняя размер.
    truncate: bool,
}

impl Damaging {
    fn new(dir: PathBuf, at_block: usize, truncate: bool) -> Self {
        Self {
            dir,
            at_block,
            tick: std::sync::atomic::AtomicUsize::new(0),
            truncate,
        }
    }

    fn damage(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(".tn-part-") {
                continue;
            }
            let path = entry.path();
            if self.truncate {
                if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
                    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
                    let _ = file.set_len(len / 2);
                }
            } else {
                let Ok(mut bytes) = fs::read(&path) else {
                    continue;
                };
                if let Some(byte) = bytes.last_mut() {
                    *byte = byte.wrapping_add(1);
                }
                let _ = fs::write(&path, bytes);
            }
            return;
        }
    }
}

impl tn_fs::ops::Control for Damaging {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn add_bytes(&self, _bytes: u64) {
        let tick = self
            .tick
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        // Портим на каждом блоке начиная с N-го: тогда порча видна и после последней записи,
        // а не затирается следующей (обрезанный файл дописывается с прежнего смещения).
        if tick >= self.at_block {
            self.damage();
        }
    }
}

/// Файл в несколько блоков: порча должна попасть в середину записи, а не в её начало.
fn multi_block_file(temp: &TempDir, name: &str) -> PathBuf {
    let path = temp.join(name);
    let mut body = Vec::with_capacity(1024 * 1024);
    for index in 0..(1024 * 1024 / 4) {
        body.extend_from_slice(&(index as u32).to_le_bytes());
    }
    fs::write(&path, &body).expect("файл в мегабайт");
    path
}

#[test]
fn a_damaged_part_is_never_published_and_the_leftover_is_named() {
    // Приёмка `FM-60`: «скопировано» без сверки — догадка. Часть записи испорчена (обрезана),
    // значит имени назначения не занимать, а остаток назвать: иначе испорченная копия выглядит
    // готовой, а `.tn-part-*` никто не найдёт (`FS-SAFETY.md` §1.5).
    let temp = TempDir::new("verify-damage");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = multi_block_file(&temp, "big.bin");
    let control = Damaging::new(dest_dir.clone(), 2, true);

    // Отчёт приходит вместе с ошибкой, а не вместо неё: на диске остался `.tn-part-*`, и молчать
    // об этом нельзя (договор `OpReport`, `FS-SAFETY.md` §1.5).
    let report = ops::copy_with(
        std::slice::from_ref(&source),
        &dest_dir,
        ConflictPolicy::Ask,
        &control,
        ops::VerifyMode::Size,
    )
    .expect("отчёт, а не голый отказ");
    let error = report.error.clone().expect("отказ назван в отчёте");
    assert_eq!(error.code(), "verify-failed", "{error}");
    assert_eq!(report.files, 0, "ни один файл не считается скопированным");
    assert_eq!(report.verify_failed.len(), 1, "{:?}", report.verify_failed);
    assert_eq!(report.parts_left.len(), 1, "остаток назван");
    assert_eq!(report.state(), ops::OpState::Partial, "не «готово» и не «ничего»");
    assert!(!dest_dir.join("big.bin").exists(), "имя назначения не занято");
    let leftovers: Vec<String> = fs::read_dir(&dest_dir)
        .expect("каталог")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(leftovers.len(), 1, "остался ровно один остаток: {leftovers:?}");
    assert!(leftovers[0].starts_with(".tn-part-"), "{leftovers:?}");
}

#[test]
fn a_damaged_byte_of_the_same_size_is_caught_by_the_checksum() {
    // Та же порча, но размер не меняется: без свёртки её не видно вовсе — «размер тот же, значит
    // скопировалось». CRC-32 ловит, и в отчёте названо, что именно не сошлось.
    let temp = TempDir::new("verify-bytes");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = multi_block_file(&temp, "big.bin");
    let control = Damaging::new(dest_dir.clone(), 2, false);

    let report = ops::copy_with(
        std::slice::from_ref(&source),
        &dest_dir,
        ConflictPolicy::Ask,
        &control,
        ops::VerifyMode::SizeCrc32,
    )
    .expect("отчёт, а не голый отказ");
    let error = report.error.clone().expect("отказ назван в отчёте");
    assert_eq!(error.code(), "verify-failed", "{error}");
    assert!(
        matches!(
            report.verify_failed.first().map(|one| &one.what),
            Some(ops::VerifyWhat::Crc32 { .. })
        ),
        "названо, что не сошлось: {:?}",
        report.verify_failed
    );
    assert_eq!(report.files, 0);
    assert!(!dest_dir.join("big.bin").exists(), "имя назначения не занято");
}

#[test]
fn a_size_only_check_lets_a_same_size_damage_through() {
    // Граница обещания, названная в карточке: `Size` сверяет только размер. Тот же испорченный
    // байт при `Size` проходит — это не баг, а цена дешёвой проверки, и она здесь зафиксирована,
    // чтобы никто не считал `Size` доказательством «байты те».
    let temp = TempDir::new("verify-size-only");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = multi_block_file(&temp, "big.bin");
    let control = Damaging::new(dest_dir.clone(), 2, false);

    let report = ops::copy_with(
        std::slice::from_ref(&source),
        &dest_dir,
        ConflictPolicy::Ask,
        &control,
        ops::VerifyMode::Size,
    )
    .expect("размер совпал: с точки зрения `Size` копия годная");
    assert_eq!(report.files, 1);
    assert!(report.verify_failed.is_empty());
    assert_eq!(
        fs::read(dest_dir.join("big.bin")).expect("копия").len(),
        fs::read(&source).expect("источник").len(),
        "размер тот же — именно поэтому `Size` тут молчит"
    );
}

#[test]
fn off_changes_nothing_and_promises_nothing() {
    // Приёмка `FM-60`, пункт 1: `Off` не меняет ни одного числа в отчёте и ни одного байта на диске.
    let temp = TempDir::new("verify-off");
    let source_dir = temp.join("src");
    let dest_dir = temp.join("dst");
    fs::create_dir_all(&source_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();
    let source = multi_block_file(&temp, "big.bin");

    let report = ops::copy_with(
        std::slice::from_ref(&source),
        &dest_dir,
        ConflictPolicy::Ask,
        &crate::cancel_fresh(),
        ops::VerifyMode::Off,
    )
    .expect("копия");
    assert_eq!(report.files, 1);
    assert!(report.verify_failed.is_empty(), "проверок не было — и отчёта о них тоже");
    assert!(report.notes.is_empty(), "оговорок нет: снимок источника не снимался");
    assert!(dest_dir.join("big.bin").exists());
}

#[test]
fn verify_mode_names_are_one_grammar_for_every_door() {
    // Подписи разбираются одинаково из меню, протокола и тестов: `crc32` и `size-crc32` — одно.
    assert_eq!(ops::VerifyMode::parse("off"), Some(ops::VerifyMode::Off));
    assert_eq!(ops::VerifyMode::parse(""), Some(ops::VerifyMode::Off));
    assert_eq!(ops::VerifyMode::parse("size"), Some(ops::VerifyMode::Size));
    assert_eq!(
        ops::VerifyMode::parse("crc32"),
        Some(ops::VerifyMode::SizeCrc32)
    );
    assert_eq!(
        ops::VerifyMode::parse("size-crc32"),
        Some(ops::VerifyMode::SizeCrc32)
    );
    assert_eq!(
        ops::VerifyMode::parse("SHA-256"),
        Some(ops::VerifyMode::SizeSha256)
    );
    assert_eq!(ops::VerifyMode::parse("md5"), None, "неизвестное — отказ");
    for mode in [
        ops::VerifyMode::Off,
        ops::VerifyMode::Size,
        ops::VerifyMode::SizeCrc32,
        ops::VerifyMode::SizeSha256,
    ] {
        assert_eq!(ops::VerifyMode::parse(mode.id()), Some(mode));
    }
}
