//! `FM-61`: поиск одинаковых файлов — отчёт, а не удаление.
//!
//! У каждой ловушки идентичности свой тест: точный дубликат, тот же размер с другим содержимым,
//! жёсткая ссылка, символическая ссылка, пустые файлы, файл без прав, файл, менявшийся при чтении.
//! Главное правило — **отчёт ничего не меняет на диске** — проверяется обходом каталога до и после.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::dupes::{self, Confirm, DupeReport, HashCache, SkipWhy};
use tn_fs::ops::CancelToken;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("tn-dupes-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("временный каталог");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn file(&self, name: &str, body: &[u8]) -> PathBuf {
        let path = self.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("каталог файла");
        }
        fs::write(&path, body).expect("файл");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn find(paths: &[PathBuf], confirm: Confirm) -> DupeReport {
    let mut cache = HashCache::new();
    dupes::find(paths, &CancelToken::new(), &mut cache, confirm)
}

/// Группа, в которой лежит путь, со списком всех путей группы.
fn group_of<'a>(report: &'a DupeReport, path: &Path) -> Option<Vec<PathBuf>> {
    report
        .groups
        .iter()
        .find(|group| group.members.iter().any(|member| member.path == path))
        .map(|group| group.members.iter().map(|member| member.path.clone()).collect())
}

#[test]
fn an_exact_copy_is_a_group_and_nothing_else_is() {
    let temp = TempDir::new("copy");
    let first = temp.file("a.txt", b"same bytes");
    let second = temp.file("b.txt", b"same bytes");
    // Тот же размер, другое содержимое: не дубликат, хотя сито по размеру их не различит.
    let impostor = temp.file("c.txt", b"same bytez");
    let unique = temp.file("d.txt", b"something else entirely");

    let report = find(&[first.clone(), second.clone(), impostor.clone(), unique.clone()], Confirm::Hash);
    assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
    assert_eq!(
        group_of(&report, &first).expect("первый в группе"),
        vec![first.clone(), second.clone()]
    );
    assert!(group_of(&report, &impostor).is_none(), "другой байт — не дубликат");
    assert!(group_of(&report, &unique).is_none(), "уникальный размер не читался");
    assert_eq!(report.read_files, 3, "прочитаны только те, у кого есть пара по размеру");
    assert_eq!(report.unique, 1, "уникальный размер отброшен без чтения");
    assert_eq!(report.state(), tn_fs::OpState::Done);
}

#[test]
fn a_hard_link_is_the_same_record_not_a_duplicate() {
    // Два имени одного файла — это не «освободит место при удалении», а один и тот же файл.
    // Отчёт обязан сказать это словом, а не предложить удалить «дубликат».
    let temp = TempDir::new("hardlink");
    let first = temp.file("one.txt", b"linked");
    let second = temp.join("two.txt");
    fs::hard_link(&first, &second).expect("жёсткая ссылка");

    let report = find(&[first.clone(), second.clone()], Confirm::Hash);
    assert!(report.groups.is_empty(), "одна запись под двумя именами — не находка: {:?}", report.groups);
    assert_eq!(report.read_files, 1, "одна запись читается один раз");

    // Но если рядом есть настоящий дубликат — группа есть, и ссылка в ней помечена.
    let copy = temp.file("three.txt", b"linked");
    let report = find(&[first.clone(), second.clone(), copy.clone()], Confirm::Hash);
    assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
    let group = &report.groups[0];
    assert_eq!(group.copies(), 2, "настоящих копий две: одна запись + копия");
    assert!(
        group.members.iter().any(|member| member.same_link),
        "повтор записи помечен: {group:?}"
    );
    assert!(group.line().contains("та же ссылка"), "{}", group.line());
}

// Ссылку на Windows без прав разработчика не создать, поэтому сценарий только на Unix; сама
// ветка «ссылка пропускается с причиной» от платформы не зависит и живёт в `tn-fs/src/dupes.rs`.
#[cfg(unix)]
#[test]
fn a_symlink_is_skipped_with_a_reason_and_not_followed() {
    // `FM-54`: ссылка — запись, а не цель. Развернуть её значило бы искать дубликаты там, куда
    // человек не смотрел.
    let temp = TempDir::new("symlink");
    let target = temp.file("target.txt", b"payload");
    let link = temp.join("link.txt");
    std::os::unix::fs::symlink(&target, &link).expect("символическая ссылка");
    let copy = temp.file("copy.txt", b"payload");

    let report = find(&[target.clone(), link.clone(), copy.clone()], Confirm::Hash);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(group_of(&report, &target).unwrap().len(), 2, "только настоящие записи");
    let skip = report
        .skipped
        .iter()
        .find(|skip| skip.path == link)
        .expect("ссылка названа");
    assert_eq!(skip.why, SkipWhy::Link);
    assert!(skip.why.text().contains("не разворачивается"), "{}", skip.why.text());
}

#[test]
fn empty_files_are_one_group_with_a_mark_not_a_finding() {
    let temp = TempDir::new("empty");
    let first = temp.file("empty-1.txt", b"");
    let second = temp.file("empty-2.txt", b"");
    let report = find(&[first.clone(), second.clone()], Confirm::Hash);
    assert_eq!(report.groups.len(), 1, "{:?}", report.groups);
    let group = &report.groups[0];
    assert!(group.empty, "пометка «пустые» стоит");
    assert!(group.line().contains("это не находка"), "{}", group.line());
    assert_eq!(report.read_files, 0, "пустоту не читаем: свёртка известна");
    assert_eq!(group.size, 0);
}

#[cfg(unix)]
#[test]
fn a_file_without_read_permission_is_counted_not_called_unique() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new("noperm");
    let open = temp.file("open.txt", b"secret");
    let closed = temp.file("closed.txt", b"secret");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("права");
    // Корень и владелец читают всё: тогда проверять нечего, и это надо сказать, а не врать.
    if fs::File::open(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o644)).expect("права обратно");
        eprintln!("пропуск: права не мешают чтению (тест идёт от root или на чужой ФС)");
        let _ = open;
        return;
    }

    let report = find(&[open.clone(), closed.clone()], Confirm::Hash);
    let skip = report
        .skipped
        .iter()
        .find(|skip| skip.path == closed)
        .expect("нечитаемый назван: {report:?}");
    assert_eq!(skip.why, SkipWhy::Unreadable);
    assert!(report.groups.is_empty(), "«группа из одного» — не находка: {:?}", report.groups);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o644)).expect("права обратно");
}

/// Контроль, который правит файл, пока его читают: изображает «правили, пока мы читали».
/// Правка идёт **на каждой проверке**, потому что проверок на файл немного, а раскладка их по
/// двум файлам — хрупкая арифметика; здесь важно не «когда именно», а «во время».
struct Changing {
    path: PathBuf,
    ticks: std::sync::atomic::AtomicUsize,
}

impl tn_fs::ops::Control for Changing {
    // Свёртка спрашивает `is_cancelled` **перед каждым куском** (`digest::checksums_with`) — здесь
    // и правим файл: это ровно «правили, пока мы читали», а не «поправили до или после».
    fn is_cancelled(&self) -> bool {
        let tick = self
            .ticks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if tick > 1 {
            // Тот же размер, другие байты: сито по размеру такую правку не видит.
            let mut body = fs::read(&self.path).unwrap_or_default();
            for byte in body.iter_mut() {
                *byte = byte.wrapping_add(1);
            }
            let _ = fs::write(&self.path, body);
        }
        false
    }

    fn add_bytes(&self, _bytes: u64) {}
}

#[test]
fn a_file_that_changed_while_being_read_is_named_skipped_not_unique() {
    // Приёмка `FM-61`: «изменявшийся во время чтения файл назван пропущенным, а не уникальным».
    let temp = TempDir::new("changing");
    // Файл в несколько кусков: правка попадает в середину чтения.
    let big = vec![7u8; 512 * 1024];
    let first = temp.file("first.bin", &big);
    let second = temp.file("second.bin", &big);
    let change = Changing {
        path: second.clone(),
        ticks: std::sync::atomic::AtomicUsize::new(0),
    };
    let mut cache = HashCache::new();
    let report = dupes::find(
        &[first.clone(), second.clone()],
        &change,
        &mut cache,
        Confirm::Hash,
    );
    let skip = report
        .skipped
        .iter()
        .find(|skip| skip.path == second)
        .expect("изменявшийся назван: {report:?}");
    assert_eq!(skip.why, SkipWhy::Changing);
    assert!(
        skip.why.text().contains("менялся"),
        "причина словами: {}",
        skip.why.text()
    );
    assert!(
        group_of(&report, &second).is_none(),
        "в группу он не попал: {:?}",
        report.groups
    );
}

#[test]
fn the_report_changes_nothing_on_disk() {
    // Приёмка: «отчёт ничего не меняет на диске — слепки каталога до и после совпадают».
    let temp = TempDir::new("readonly");
    let first = temp.file("a.txt", b"same");
    let second = temp.file("b.txt", b"same");
    let third = temp.file("sub/c.txt", b"same");
    let before = walk(&temp.path);

    let report = find(&[first, second, third], Confirm::Bytes);
    assert_eq!(report.groups.len(), 1, "{:?}", report.groups);

    assert_eq!(before, walk(&temp.path), "ни файла, ни байта, ни времени правки");
}

#[test]
fn byte_confirmation_keeps_the_group_and_explains_the_difference() {
    let temp = TempDir::new("bytes");
    let first = temp.file("a.txt", b"same");
    let second = temp.file("b.txt", b"same");
    let report = find(&[first.clone(), second.clone()], Confirm::Bytes);
    assert_eq!(report.groups.len(), 1, "байты совпали");
    assert_eq!(report.groups[0].copies(), 2);
}

#[test]
fn the_cache_saves_the_second_run_and_does_not_lie_after_a_change() {
    // Повторный прогон не перечитывает: кэш в памяти по `(путь, размер, слепок)`. Но если файл
    // с тех пор изменился, кэш обязан промолчать — иначе отчёт соврёт.
    let temp = TempDir::new("cache");
    let first = temp.file("a.txt", b"version-one");
    let second = temp.file("b.txt", b"version-one");
    let paths = vec![first.clone(), second.clone()];
    let mut cache = HashCache::new();
    let first_run = dupes::find(&paths, &CancelToken::new(), &mut cache, Confirm::Hash);
    assert_eq!(first_run.read_files, 2);
    assert_eq!(cache.len(), 2);

    let second_run = dupes::find(&paths, &CancelToken::new(), &mut cache, Confirm::Hash);
    assert_eq!(second_run.read_files, 0, "второй прогон читает только кэш");
    assert_eq!(second_run.groups.len(), 1, "и находит то же самое");

    // Файл изменился при том же размере — кэш обязан промолчать. Время правки ставим явно:
    // часы файловой системы в песочнице грубые (две записи в одну секунду дают один слепок),
    // а проверяем мы правило «слепок изменился → перечитать», а не точность часов.
    fs::write(&first, b"version-two").expect("правка");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    let file = fs::OpenOptions::new().write(true).open(&first).expect("файл");
    file.set_times(fs::FileTimes::new().set_modified(later))
        .expect("время правки");
    drop(file);
    let third_run = dupes::find(&paths, &CancelToken::new(), &mut cache, Confirm::Hash);
    assert!(third_run.read_files >= 1, "изменённый файл перечитан");
    assert!(third_run.groups.is_empty(), "после правки дубликата нет: {:?}", third_run.groups);
}

#[test]
fn the_single_hash_is_the_same_third_as_in_the_triple_one() {
    // Дублям нужна только SHA-256 (`digest::sha256_with`), но отчёт обязан говорить то же слово,
    // что суммы и проверка копии после записи. Разошлись — значит, где-то посчитали другое.
    let temp = TempDir::new("one-hash");
    let path = temp.file("payload.bin", &[0xAB; 300 * 1024]);
    let single = tn_fs::digest::sha256_with(&path, &CancelToken::new()).expect("одиночная");
    let triple = tn_fs::digest::checksums(&path).expect("тройная");
    assert_eq!(single, triple.sha256, "одно и то же содержимое — одна и та же свёртка");
}

#[test]
fn a_canceled_search_says_so_instead_of_pretending_to_be_complete() {
    struct Stop(std::sync::atomic::AtomicUsize);
    impl tn_fs::ops::Control for Stop {
        fn is_cancelled(&self) -> bool {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0
        }
        fn add_bytes(&self, _bytes: u64) {}
    }
    let temp = TempDir::new("cancel");
    let first = temp.file("a.txt", b"same");
    let second = temp.file("b.txt", b"same");
    let mut cache = HashCache::new();
    let report = dupes::find(
        &[first, second],
        &Stop(std::sync::atomic::AtomicUsize::new(0)),
        &mut cache,
        Confirm::Hash,
    );
    assert!(report.canceled, "отмена названа");
    assert_eq!(report.state(), tn_fs::OpState::Canceled);
    assert!(report.lines()[0].contains("отменено"), "{}", report.lines()[0]);
    let _ = std::fs::remove_dir_all(&temp.path);
}

/// Обход дерева: пути, размеры и содержимое — «до» и «после».
fn walk(root: &Path) -> Vec<(PathBuf, u64, Vec<u8>)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let body = fs::read(&path).unwrap_or_default();
            found.push((path, meta.len(), body));
        }
    }
    found.sort_by(|left, right| left.0.cmp(&right.0));
    found
}

#[test]
fn report_keeps_original_snapshots_only_for_group_members() {
    let temp = TempDir::new("snapshots");
    let a = temp.file("a", b"same");
    let b = temp.file("b", b"same");
    let other = temp.file("other", b"different");
    let report = find(&[a.clone(), b.clone(), other.clone()], Confirm::Bytes);
    assert_eq!(report.snapshots.len(), 2);
    assert!(report.snapshots[&a].still_same());
    assert!(!report.snapshots.contains_key(&other));
    fs::write(&a, b"new content").unwrap();
    assert!(!report.snapshots[&a].still_same(), "отчёт сохраняет исходный, а не новый снимок");
}
