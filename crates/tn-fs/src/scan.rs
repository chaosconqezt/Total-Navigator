//! Чтение каталога: плоский список без сортировки — порядок задаёт панель.
//! Каталог читается **партиями**: панель на 50 000 файлов не должна быть пустой, пока не прочитан
//! последний — первая партия отдаётся сразу, остальные по мере обхода, и панель дополняется на
//! ходу. Кому нужен весь список сразу (протокол, `screen`), тот ждёт последнюю партию.

use std::path::{Path, PathBuf};

use tn_core::entry::{EntryKind, FileEntry};

use crate::error::FsError;

/// Сколько элементов отдаётся в первой партии: столько, сколько помещается на
/// экран с запасом, — панель наполняется одним чтением, без видимой паузы.
pub const FIRST_BATCH: usize = 200;

/// Размер следующих партий. Крупнее — меньше перерисовок, мельче — живее кадры.
pub const BATCH: usize = 1000;

/// Все элементы каталога, включая скрытые: скрытие — дело панели, а не скана,
/// иначе переключение `Ctrl+H` требовало бы перечитывания диска.
pub fn scan_dir(path: &Path) -> Result<Vec<FileEntry>, FsError> {
    let mut entries = Vec::new();
    scan_dir_batched(path, |batch, _last| {
        entries.extend(batch);
        true
    })?;
    Ok(entries)
}

/// Читает каталог партиями: `emit(партия, последняя)`.
/// `emit` возвращает `false`, если партию принимать больше некуда (панель ушла, окно закрылось) —
/// тогда обход прекращается на середине и работа не тратится зря. Последняя партия приходит
/// всегда, даже пустая: по ней потребитель узнаёт, что чтение закончилось.
pub fn scan_dir_batched<F>(path: &Path, mut emit: F) -> Result<(), FsError>
where
    F: FnMut(Vec<FileEntry>, bool) -> bool,
{
    let read = std::fs::read_dir(path).map_err(|error| FsError::from_io(&error, path))?;
    let mut batch = Vec::with_capacity(FIRST_BATCH);
    let mut limit = FIRST_BATCH;
    for item in read {
        let item = item.map_err(|error| FsError::from_io(&error, path))?;
        let Some(entry) = entry_of(&item) else {
            // Элемент исчез между чтением каталога и запросом метаданных:
            // пропускаем, это не ошибка пользователя и не повод падать.
            continue;
        };
        batch.push(entry);
        if batch.len() >= limit {
            if !emit(std::mem::take(&mut batch), false) {
                return Ok(());
            }
            limit = BATCH;
            batch = Vec::with_capacity(BATCH);
        }
    }
    let _ = emit(batch, true);
    Ok(())
}

/// Один элемент каталога. `None` — элемент исчез или метаданные не читаются.
fn entry_of(item: &std::fs::DirEntry) -> Option<FileEntry> {
    // Follow the target for navigation, but keep the original path for operations.
    let metadata = std::fs::metadata(item.path())
        .or_else(|_| item.metadata())
        .ok()?;
    let kind = if metadata.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let size = if metadata.is_dir() { 0 } else { metadata.len() };
    Some(FileEntry::new(
        item.path(),
        kind,
        size,
        metadata.modified().ok(),
        metadata.created().ok(),
    ))
}

/// Прочитать только непосредственные каталоги родителя — для одного узла дерева.
/// Выполняется вызывающей оболочкой через фоновый пул, не из рендера.
pub fn scan_child_directories(path: &Path) -> Result<Vec<PathBuf>, FsError> {
    let read = std::fs::read_dir(path).map_err(|error| FsError::from_io(&error, path))?;
    let mut directories = Vec::new();
    for item in read {
        let item = item.map_err(|error| FsError::from_io(&error, path))?;
        let entry_path = item.path();
        // Follow directory symlinks consistently with panel navigation; tree state
        // tracks paths, while cycle protection is unnecessary because only one level
        // is read per expansion.
        if std::fs::metadata(&entry_path)
            .or_else(|_| item.metadata())
            .is_ok_and(|metadata| metadata.is_dir())
        {
            directories.push(entry_path);
        }
    }
    directories.sort();
    directories.dedup();
    Ok(directories)
}

/// Предел вложенности обхода ветки: глубже — пропуск, но сказанный вслух.
pub const MAX_BRANCH_DEPTH: usize = 32;
/// Бюджеты защищают интерфейс и память от огромного дерева/потока ошибок.
pub const MAX_BRANCH_ENTRIES: usize = 100_000;
pub const MAX_BRANCH_FAILURES: usize = 1_000;
/// Максимум корней в одном grouped-job; число дополнительных отмеченных папок показывается явно.
pub const MAX_BRANCH_ROOTS: usize = 1_000;
const BRANCH_CANCEL_EVERY: usize = 128;

/// Что прочиталось при обходе ветки и что нет.
#[derive(Clone, Debug, Default)]
pub struct BranchScan {
    /// Файлы вложенных каталогов, подпись — путь от корня (`sub/dir/file.txt`).
    pub entries: Vec<FileEntry>,
    /// Каталоги или записи, которые не удалось прочитать: путь от корня и причина.
    pub failed: Vec<(PathBuf, String)>,
    /// Пропущенные подробности ошибок сверх `MAX_BRANCH_FAILURES`.
    pub failed_omitted: usize,
    /// Достигнут бюджет файлов: список заведомо неполон.
    pub truncated: bool,
}

impl BranchScan {
    /// Всё ли прочитано: нет ошибок и не достигнут предел результата.
    pub fn is_complete(&self) -> bool {
        self.failed.is_empty() && self.failed_omitted == 0 && !self.truncated
    }
}

/// Обход ветки без отмены — совместимая дверь для вызывающих, которым нечего отменять.
pub fn scan_branch(path: &Path) -> Result<BranchScan, FsError> {
    scan_branch_with_control(path, &NeverCancel, MAX_BRANCH_ENTRIES)
}

/// Обход ветки с кооперативной отменой и бюджетом результата. Внешняя оболочка может передать
/// оставшийся общий бюджет, чтобы несколько выбранных корней не умножали предел.
pub fn scan_branch_with_control(
    path: &Path,
    control: &dyn crate::ops::Control,
    entry_limit: usize,
) -> Result<BranchScan, FsError> {
    let entry_limit = entry_limit.min(MAX_BRANCH_ENTRIES);
    if !path.is_dir() {
        return Err(FsError::from_io(
            &std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a directory"),
            path,
        ));
    }
    let mut scan = BranchScan::default();
    let mut failure_details = 0usize;
    let mut visited = 0usize;
    if entry_limit == 0 {
        scan.truncated = true;
    } else {
        walk_branch(
            path,
            Path::new(""),
            0,
            &mut scan,
            &mut failure_details,
            &mut visited,
            entry_limit,
            true,
            control,
        )?;
    }
    if scan.failed_omitted > 0 {
        scan.failed.push((
            PathBuf::from("…"),
            format!("подробности ещё {} ошибок опущены", scan.failed_omitted),
        ));
    }
    if scan.truncated {
        scan.failed.push((
            PathBuf::from("…"),
            format!("предел результата {entry_limit} файлов; ветка неполна"),
        ));
    }
    Ok(scan)
}

struct NeverCancel;
impl crate::ops::Control for NeverCancel {
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn record_branch_failure(
    out: &mut BranchScan,
    details: &mut usize,
    path: PathBuf,
    message: String,
) {
    if *details < MAX_BRANCH_FAILURES.saturating_sub(2) {
        out.failed.push((path, message));
        *details += 1;
    } else {
        out.failed_omitted += 1;
    }
}

/// Обход ветки. Отказ чтения корня уходит наверх; вложенные ошибки считаются и ограниченно
/// сохраняются. Отмена возвращается ошибкой: частичный результат не должен применяться.
#[allow(clippy::too_many_arguments)]
fn walk_branch(
    root: &Path,
    relative: &Path,
    depth: usize,
    out: &mut BranchScan,
    failure_details: &mut usize,
    visited: &mut usize,
    entry_limit: usize,
    is_root: bool,
    control: &dyn crate::ops::Control,
) -> Result<(), FsError> {
    if depth > MAX_BRANCH_DEPTH {
        record_branch_failure(
            out,
            failure_details,
            branch_path(relative),
            format!("глубже {MAX_BRANCH_DEPTH} уровней"),
        );
        return Ok(());
    }
    if control.is_cancelled() {
        return Err(FsError::Canceled);
    }
    let read = match std::fs::read_dir(root) {
        Ok(read) => read,
        Err(error) if is_root => return Err(FsError::from_io(&error, root)),
        Err(error) => {
            record_branch_failure(
                out,
                failure_details,
                branch_path(relative),
                FsError::from_io(&error, root).to_string(),
            );
            return Ok(());
        }
    };
    for item in read {
        *visited += 1;
        if (*visited).is_multiple_of(BRANCH_CANCEL_EVERY) && control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        // Ошибка перечисления и непрочитанные метаданные — не «этого файла нет».
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                record_branch_failure(
                    out,
                    failure_details,
                    branch_path(relative),
                    FsError::from_io(&error, root).to_string(),
                );
                continue;
            }
        };
        let Some(entry) = entry_of(&item) else {
            record_branch_failure(
                out,
                failure_details,
                branch_path(&relative.join(item.file_name())),
                "метаданные не прочитались".to_string(),
            );
            continue;
        };
        let name = entry.name().to_string_lossy().into_owned();
        let child = relative.join(&name);
        // Раскрываем только настоящий каталог. Каталожные ссылки сюда не попадают:
        // обход по ним может уйти наружу или зациклиться. Они показываются
        // элементом ветки ниже — в обычной панели видны, прятать их нельзя.
        // Ошибка `file_type` — не «не каталог»: содержимое могло остаться
        // непрочитанным, и ветка обязана сказать об этом в `failed`.
        let descend = if entry.is_dir() {
            match item.file_type() {
                Ok(kind) => kind.is_dir(),
                Err(error) => {
                    record_branch_failure(
                        out,
                        failure_details,
                        branch_path(&child),
                        FsError::from_io(&error, &item.path()).to_string(),
                    );
                    false
                }
            }
        } else {
            false
        };
        if descend {
            walk_branch(
                &item.path(),
                &child,
                depth + 1,
                out,
                failure_details,
                visited,
                entry_limit,
                false,
                control,
            )?;
            if out.truncated {
                return Ok(());
            }
            continue;
        }
        if out.entries.len() >= entry_limit {
            out.truncated = true;
            record_branch_failure(
                out,
                failure_details,
                branch_path(relative),
                format!("предел результата {entry_limit} файлов; ветка неполна"),
            );
            return Ok(());
        }
        out.entries.push(FileEntry::with_display_name(
            item.path(),
            branch_name(&child),
            entry.kind(),
            entry.size(),
            entry.modified(),
        ));
        control.add_file();
        control.add_bytes(entry.size());
    }
    Ok(())
}

/// Подпись непрочитанного каталога: путь от корня, корень — точкой.
fn branch_path(relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        relative.to_path_buf()
    }
}

/// Подпись строки ветки: компоненты пути через `/`, без разделителя платформы.
fn branch_name(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, files: usize) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("tn-scan-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        for index in 0..files {
            std::fs::write(path.join(format!("f{index:04}.txt")), b"x").expect("файл");
        }
        path
    }

    #[test]
    fn the_first_batch_holds_a_screen_and_the_last_batch_is_always_announced() {
        let path = dir("batches", 450);
        let mut batches: Vec<(usize, bool)> = Vec::new();
        let mut total = 0;
        scan_dir_batched(&path, |batch, last| {
            total += batch.len();
            batches.push((batch.len(), last));
            true
        })
        .expect("скан");
        assert_eq!(total, 450, "все элементы дошли");
        assert_eq!(
            batches[0],
            (FIRST_BATCH, false),
            "первая партия — ровно экран с запасом"
        );
        assert_eq!(
            batches.len(),
            2,
            "450 файлов — это первая и последняя партия"
        );
        assert_eq!(batches[1], (450 - FIRST_BATCH, true), "{batches:?}");
    }

    #[test]
    fn an_empty_directory_answers_with_one_empty_final_batch() {
        let path = dir("empty", 0);
        let mut batches = Vec::new();
        scan_dir_batched(&path, |batch, last| {
            batches.push((batch.len(), last));
            true
        })
        .expect("скан");
        assert_eq!(batches, vec![(0, true)], "конец чтения объявлен всегда");
    }

    #[test]
    fn a_reader_that_stops_early_stops_the_walk() {
        let path = dir("stop", 300);
        let mut saw_first = false;
        scan_dir_batched(&path, |batch, _last| {
            saw_first = saw_first || !batch.is_empty();
            false
        })
        .expect("скан");
        assert!(saw_first, "первая партия всё-таки прочитана");
    }

    #[test]
    fn batched_reading_gives_the_same_entries_as_one_shot_reading() {
        let path = dir("same", 120);
        let all = scan_dir(&path).expect("скан целиком");
        let mut together = Vec::new();
        scan_dir_batched(&path, |batch, _last| {
            together.extend(batch);
            true
        })
        .expect("скан партиями");
        assert_eq!(all.len(), together.len());
        let mut left: Vec<_> = all
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        let mut right: Vec<_> = together
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        left.sort();
        right.sort();
        assert_eq!(left, right);
    }

    #[test]
    fn branch_scan_stops_at_its_entry_budget_and_reports_incompleteness() {
        let path = dir("branch-budget", 8);
        let report = scan_branch_with_control(&path, &NeverCancel, 3).expect("branch scan");
        assert_eq!(report.entries.len(), 3);
        assert!(report.truncated);
        assert!(!report.is_complete());
        assert!(
            report
                .failed
                .iter()
                .any(|(_, message)| message.contains("предел результата 3"))
        );
    }

    #[test]
    fn branch_scan_caps_error_details_and_counts_the_omitted_ones() {
        let mut scan = BranchScan::default();
        let mut stored = 0;
        for index in 0..(MAX_BRANCH_FAILURES + 200) {
            record_branch_failure(
                &mut scan,
                &mut stored,
                PathBuf::from(format!("p{index}")),
                "injected error".to_string(),
            );
        }
        if scan.failed_omitted > 0 {
            scan.failed.push((
                PathBuf::from("…"),
                format!("подробности ещё {} ошибок опущены", scan.failed_omitted),
            ));
        }
        assert!(scan.failed.len() <= MAX_BRANCH_FAILURES);
        assert_eq!(scan.failed_omitted, 202);
        assert!(!scan.is_complete());
    }

    #[test]
    fn branch_scan_observes_cancellation_before_starting() {
        let path = dir("branch-cancel", 1);
        let control = crate::ops::CancelToken::new();
        control.cancel();
        assert!(matches!(
            scan_branch_with_control(&path, &control, 10),
            Err(FsError::Canceled)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn branch_shows_a_directory_symlink_without_descending_into_it() {
        let path = dir("branch-link", 0);
        let inside = path.join("inside");
        std::fs::create_dir(&inside).expect("каталог");
        std::fs::write(inside.join("hidden.txt"), b"x").expect("файл");
        std::os::unix::fs::symlink(&inside, path.join("linkdir")).expect("ссылка");
        let report = scan_branch(&path).expect("branch scan");
        let names: Vec<String> = report
            .entries
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        assert!(
            names.iter().any(|name| name.ends_with("linkdir")),
            "ссылка-каталог видна в ветке: {names:?}"
        );
        // Настоящий каталог `inside` обход раскрывает (его файл виден), а вот
        // путь под ссылкой `linkdir/` появляться не должен: внутрь ссылки
        // обход не идёт, иначе тот же файл показался бы дважды.
        assert!(
            names.iter().any(|name| name == "inside/hidden.txt"),
            "настоящий каталог раскрыт: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.starts_with("linkdir/")),
            "внутрь ссылки обход не идёт: {names:?}"
        );
    }

    #[test]
    fn a_missing_directory_is_an_error_on_the_first_call() {
        let missing = std::env::temp_dir().join("tn-scan-nope-does-not-exist");
        let error = scan_dir_batched(&missing, |_, _| true);
        assert!(error.is_err(), "ошибку видит тот, кто начал чтение");
    }
}
