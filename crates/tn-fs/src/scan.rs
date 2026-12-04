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
    let metadata = std::fs::metadata(item.path()).or_else(|_| item.metadata()).ok()?;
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

/// Предел вложенности обхода ветки: глубже — пропуск, но **сказанный** вслух:
/// каталог попадает в `BranchScan::failed`, а не исчезает из списка молча.
pub const MAX_BRANCH_DEPTH: usize = 32;

/// Что прочиталось при обходе ветки и что нет.
/// Список неполон ровно тогда, когда `failed` не пуст, и человек вправе это знать: молча выпавший
/// каталог — это «файлов нет», хотя они есть. Так же устроен поиск (`SearchReport::failed`), а TC
/// рисует псевдо-строку `<Read error!>`, Far показывает ошибку.
#[derive(Clone, Debug, Default)]
pub struct BranchScan {
    /// Файлы вложенных каталогов, подпись — путь от корня (`sub/dir/file.txt`).
    pub entries: Vec<FileEntry>,
    /// Каталоги, которые не удалось прочитать: путь от корня и причина.
    pub failed: Vec<(PathBuf, String)>,
}

impl BranchScan {
    /// Всё ли прочитано: пустой `failed` — да.
    pub fn is_complete(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Ветка: все файлы вложенных каталогов плоским списком.
///
/// В имени стоит путь от корня (`sub/dir/file.txt`) — панель показывает его как имя,
/// поэтому строка сама говорит, откуда файл. Разделитель — `/` на любой платформе: это
/// подпись, а не путь. Каталоги в список не попадают (контейнеры, а не элементы),
/// ссылки на каталоги не раскрываются — иначе обход зациклился бы на `a -> ..`.
/// Корень, который не читается, — `Err`; некорректный вложенный каталог ошибкой не
/// считается: он попадает в `BranchScan::failed`, а остальное дерево остаётся видно.
pub fn scan_branch(path: &Path) -> Result<BranchScan, FsError> {
    if !path.is_dir() {
        return Err(FsError::from_io(
            &std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a directory"),
            path,
        ));
    }
    let mut scan = BranchScan::default();
    walk_branch(path, Path::new(""), 0, &mut scan, true)?;
    Ok(scan)
}

/// Обход ветки. `is_root` — отказ чтения корня уходит наверх ошибкой, отказ
/// вложенного каталога записывается в `failed` и обход идёт дальше.
fn walk_branch(
    root: &Path,
    relative: &Path,
    depth: usize,
    out: &mut BranchScan,
    is_root: bool,
) -> Result<(), FsError> {
    if depth > MAX_BRANCH_DEPTH {
        out.failed.push((
            branch_path(relative),
            format!("глубже {MAX_BRANCH_DEPTH} уровней"),
        ));
        return Ok(());
    }
    let read = match std::fs::read_dir(root) {
        Ok(read) => read,
        Err(error) if is_root => return Err(FsError::from_io(&error, root)),
        Err(error) => {
            out.failed
                .push((branch_path(relative), FsError::from_io(&error, root).to_string()));
            return Ok(());
        }
    };
    for item in read {
        // Ошибка перечисления и непрочитанные метаданные — не «этого файла нет»: имя есть,
        // а панель его не покажет. Молча выпавшая запись — это «файлов нет», хотя они есть,
        // поэтому причина идёт в `failed` рядом с непрочитанными каталогами.
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                out.failed.push((branch_path(relative), FsError::from_io(&error, root).to_string()));
                continue;
            }
        };
        let Some(entry) = entry_of(&item) else {
            out.failed.push((
                branch_path(&relative.join(item.file_name())),
                "метаданные не прочитались".to_string(),
            ));
            continue;
        };
        let name = entry.name().to_string_lossy().into_owned();
        let child = relative.join(&name);
        if entry.is_dir() {
            // Ссылка на каталог — не контейнер для обхода: она может вести наружу
            // и обратно. Так же решено в первой версии.
            if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                walk_branch(&item.path(), &child, depth + 1, out, false)?;
            }
            continue;
        }
        out.entries.push(FileEntry::with_display_name(
            item.path(),
            branch_name(&child),
            entry.kind(),
            entry.size(),
            entry.modified(),
        ));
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
        assert_eq!(batches.len(), 2, "450 файлов — это первая и последняя партия");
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
        let mut left: Vec<_> = all.iter().map(|entry| entry.display().to_string()).collect();
        let mut right: Vec<_> = together.iter().map(|entry| entry.display().to_string()).collect();
        left.sort();
        right.sort();
        assert_eq!(left, right);
    }

    #[test]
    fn a_missing_directory_is_an_error_on_the_first_call() {
        let missing = std::env::temp_dir().join("tn-scan-nope-does-not-exist");
        let error = scan_dir_batched(&missing, |_, _| true);
        assert!(error.is_err(), "ошибку видит тот, кто начал чтение");
    }
}
