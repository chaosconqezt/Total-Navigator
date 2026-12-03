//! Операции, меняющие диск: копирование, перенос, удаление, создание, переименование.
//!
//! Порядок шагов и гарантии — `docs/FS-SAFETY.md`. Что легко потерять при правке:
//! копия публикуется только целиком (`.tn-part-*` → `sync_all` → `rename`); занятое
//! назначение не затирается молча (сначала резерв, потом подмена); перенос — `rename`,
//! копия только на `EXDEV`, источник снимается после того, как копия сброшена и снова
//! измерена; элементы сверяются по идентичности (`dev+ino`, иначе время рождения и
//! размер), а не только по имени; отмена останавливает остаток, но не откатывает сделанное.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::error::FsError;
use crate::names;

/// Отмена длинной операции. Клонируется дёшево: внутри `Arc`.
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

impl Control for CancelToken {
    fn is_cancelled(&self) -> bool {
        CancelToken::is_cancelled(self)
    }
}

/// Куда операция докладывает о ходе: «пора остановиться» и «столько сделано».
/// Один объект на две нужды намеренно: отмена и прогресс нужны в одном месте — внутри блока записи;
/// раздельные параметры пришлось бы протаскивать через все вызовы, и один рано или поздно забыли бы.
/// `CancelToken` — рабочая реализация, тесты подставляют счётчик, чтобы отмена пришлась ровно на N-й байт.
pub trait Control: Send + Sync {
    fn is_cancelled(&self) -> bool;

    /// Записано ещё `bytes` байт. По умолчанию — не считается.
    fn add_bytes(&self, bytes: u64) {
        let _ = bytes;
    }

    /// Один элемент опубликован целиком.
    fn add_file(&self) {}
}

/// Идентичность элемента по `FS-SAFETY.md` §3: на Unix — устройство и inode,
/// иначе — время рождения, а если его нет, то размер и время изменения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileId {
    Inode { device: u64, inode: u64 },
    /// Windows: канонический путь. Время создания и размер у двух каталогов,
    /// созданных подряд, совпадают, а путь — нет; он же нормализует регистр,
    /// поэтому смена `README` → `readme` остаётся той же записью.
    Path(PathBuf),
    Fallback { created: Option<std::time::SystemTime>, size: u64, modified: Option<std::time::SystemTime> },
    Symlink { target: PathBuf },
}

/// Снимок источника: что именно мы берём в операцию.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub id: FileId,
    pub modified: Option<std::time::SystemTime>,
}

#[cfg(unix)]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    use std::os::unix::fs::MetadataExt;
    if metadata.file_type().is_symlink() {
        return FileId::Symlink {
            target: std::fs::read_link(path).unwrap_or_default(),
        };
    }
    FileId::Inode {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

#[cfg(windows)]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    if metadata.file_type().is_symlink() {
        return FileId::Symlink {
            target: std::fs::read_link(path).unwrap_or_default(),
        };
    }
    // Время создания и размер у двух каталогов, созданных подряд, совпадают,
    // поэтому на Windows личность — канонический путь, а не метаданные.
    match std::fs::canonicalize(path) {
        Ok(canonical) => FileId::Path(canonical),
        Err(_) => fallback_id(metadata),
    }
}

#[cfg(not(any(unix, windows)))]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    if metadata.file_type().is_symlink() {
        return FileId::Symlink {
            target: std::fs::read_link(path).unwrap_or_default(),
        };
    }
    let _ = path;
    fallback_id(metadata)
}

#[cfg(not(unix))]
fn fallback_id(metadata: &std::fs::Metadata) -> FileId {
    FileId::Fallback {
        created: metadata.created().ok(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

pub fn snapshot(path: &Path) -> Result<Snapshot, FsError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    Ok(Snapshot {
        path: path.to_path_buf(),
        is_dir: metadata.is_dir(),
        is_symlink: metadata.file_type().is_symlink(),
        size: metadata.len(),
        id: file_id(&metadata, path),
        modified: metadata.modified().ok(),
    })
}

impl Snapshot {
    /// Тот ли это ещё элемент: файл могли подменить, пока мы работали.
    pub fn still_same(&self) -> bool {
        match snapshot(&self.path) {
            Ok(now) => now.id == self.id && now.size == self.size && now.modified == self.modified,
            Err(_) => false,
        }
    }
}

/// Что делать, если имя в каталоге назначения занято (`FS-SAFETY.md` §4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Спросить пользователя. Пока диалогов нет, операция останавливается на
    /// конфликте и сообщает о нём — молча ничего не затирается.
    #[default]
    Ask,
    Overwrite,
    Skip,
    /// «Оставить оба»: `name (2).ext`.
    KeepBoth,
    /// «Объединить»: для папки против папки — писать внутрь.
    Merge,
}

/// Почему операция встала на конфликте: рендер показывает это диалогом.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingConflict {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub both_dirs: bool,
}

/// Итог операции: что сделано, что пропущено, что осталось на диске.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpReport {
    /// Error after a partial result; completed changes remain available for undo.
    pub error: Option<FsError>,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub skipped: Vec<PathBuf>,
    pub overwritten: Vec<PathBuf>,
    pub pending: Option<PendingConflict>,
    pub canceled: bool,
    /// Недописанные временные имена, которые мы намеренно не убрали: их видно
    /// пользователю, и решение об удалении — его (`FS-SAFETY.md` §1.5).
    pub parts_left: Vec<PathBuf>,
    /// Что появилось в месте назначения целиком и раньше не существовало: отмена
    /// уберёт ровно это (`UndoPlan`).
    pub created: Vec<PathBuf>,
    /// Что уехало с исходного места: `(откуда, куда)`. Отмена вернёт обратно.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Что удалено: пути на исходном месте. В корзину — вернуть можно, окончательно — нет.
    pub removed: Vec<PathBuf>,
    /// Что залито в **уже существующий** каталог («объединить»): отмена за это не
    /// берётся, потому что внутри лежит и чужое, и наше.
    pub merged: Vec<PathBuf>,
}

impl OpReport {
    pub fn items(&self) -> usize {
        self.files + self.dirs
    }

    fn merge(&mut self, other: OpReport) {
        if other.error.is_some() { self.error = other.error; }
        self.files += other.files;
        self.dirs += other.dirs;
        self.bytes += other.bytes;
        self.skipped.extend(other.skipped);
        self.overwritten.extend(other.overwritten);
        self.parts_left.extend(other.parts_left);
        self.created.extend(other.created);
        self.moved.extend(other.moved);
        self.removed.extend(other.removed);
        self.merged.extend(other.merged);
        if other.pending.is_some() {
            self.pending = other.pending;
        }
    }
}

// ---------------------------------------------------------------- копирование

/// Обычный файл — или отказ **до** открытия. FIFO, сокет и устройство `File::open` блокирует
/// без таймаута и мимо всякой проверки отмены: поток (а с ним однозадачная очередь или окно)
/// вставал бы навсегда. Ссылки разворачиваются: ссылка на обычный файл — обычный файл. Каталог
/// здесь тоже отказ — у него свой путь (`read_dir`), а не чтение байтов.
pub fn regular_file(path: &Path) -> Result<std::fs::Metadata, FsError> {
    let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if metadata.is_dir() {
        return Err(FsError::IsADirectory {
            path: path.to_path_buf(),
        });
    }
    if !metadata.file_type().is_file() {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    Ok(metadata)
}

/// Копирует элементы в каталог `destination`.
pub fn copy(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    run_copy(sources, destination, policy, control, false)
}

/// Перенос: `rename`, а на другом томе — копия, проверка, снятие источника.
pub fn move_entries(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    run_copy(sources, destination, policy, control, true)
}

fn run_copy(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
) -> Result<OpReport, FsError> {
    // Назначение остаётся тем, что назвал человек: отчёт и диалог конфликта
    // показывают его путь. Канонический путь (на Windows с `\\?\`) нужен только
    // для проверки «внутрь себя» и не должен утекать в `state`.
    let meta = std::fs::metadata(destination).map_err(|error| FsError::from_io(&error, destination))?;
    if !meta.is_dir() {
        return Err(FsError::NotADirectory {
            path: destination.to_path_buf(),
        });
    }

    // Занятый файл — стоп до первого изменения: операция не выполняется
    // вовсе, а не «сколько успели» (`FS-SAFETY.md` §6).
    refuse_busy(sources)?;
    let mut report = OpReport::default();
    for source in sources {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        let part = match one_entry(source, destination, policy, control, moving, &mut report) {
            Ok(part) => part,
            // Сделанное и оставленное называются вместе с ошибкой: голый `Err` терял бы и
            // отчёт, и журнал отмены (`FS-SAFETY.md` §1.5).
            Err(error) if report.items() > 0 || !report.parts_left.is_empty() => {
                report.error = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        report.merge(part);
        if report.pending.is_some() {
            return Ok(report);
        }
    }
    Ok(report)
}

/// Отказ, если хоть один элемент держит другая программа.
/// Проверка идёт **до** операции: `FS-SAFETY.md` §6 требует «не выполняется», а не «сделали
/// половину и остановились». На Unix она всегда молчит — занятость там не видна (`tn_fs::busy`).
pub fn refuse_busy(paths: &[PathBuf]) -> Result<(), FsError> {
    for path in paths {
        if let Some(note) = crate::busy::busy_note(path) {
            return Err(FsError::Io {
                path: Some(path.clone()),
                message: note,
            });
        }
    }
    Ok(())
}

fn one_entry(
    source: &Path,
    destination_dir: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    report: &mut OpReport,
) -> Result<OpReport, FsError> {
    // 1. Снимок источника.
    let shot = snapshot(source)?;
    let name = source
        .file_name()
        .ok_or_else(|| FsError::Io {
            path: Some(source.to_path_buf()),
            message: "у источника нет имени".to_string(),
        })?
        .to_owned();
    // 2. Сверка назначения и политика конфликта.
    let candidate = destination_dir.join(&name);
    let mut out = OpReport::default();

    let target = if same_entry(&shot, &candidate) {
        // Копирование элемента в его же каталог: ничего не делаем.
        out.skipped.push(source.to_path_buf());
        return Ok(out);
    } else if std::fs::symlink_metadata(&candidate).is_ok() {
        let both_dirs = shot.is_dir
            && std::fs::symlink_metadata(&candidate)
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
        match policy {
            ConflictPolicy::Ask => {
                out.pending = Some(PendingConflict {
                    source: source.to_path_buf(),
                    destination: candidate,
                    both_dirs,
                });
                return Ok(out);
            }
            ConflictPolicy::Skip => {
                out.skipped.push(source.to_path_buf());
                return Ok(out);
            }
            ConflictPolicy::KeepBoth => unique_path(destination_dir, &name)?,
            // «Объединить» и «заменить» целятся в то же имя; разница в том, что
            // «объединить» для пары папка/файл не имеет смысла и отвергается ниже.
            ConflictPolicy::Merge | ConflictPolicy::Overwrite => {
                if policy == ConflictPolicy::Merge && !both_dirs {
                    return Err(FsError::Io {
                        path: Some(candidate),
                        message: "«объединить» возможно только для папки с папкой".to_string(),
                    });
                }
                candidate
            }
        }
    } else {
        candidate
    };

    // `canonicalize` на Windows возвращает `\\?\C:\...`; без него сравнение не видит, что копия
    // идёт внутрь себя, и обход уходит в рекурсию. Цель может ещё не существовать — тогда
    // канонизируем её родителя (каталог назначения уже проверен).
    let source_root = std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    if source.is_dir() && canonical_target(&target).starts_with(&source_root) {
        return Err(FsError::Io {
            path: Some(target),
            message: "каталог нельзя копировать или переносить внутрь себя".to_string(),
        });
    }

    // 3–5. Перенос внутри тома — это rename, копия только на EXDEV.
    if moving && !target.exists() {
        match rename_without_overwrite(source, &target, shot.is_dir)? {
            RenameAttempt::Renamed => {
                if shot.is_dir {
                    out.dirs += 1;
                } else {
                    out.files += 1;
                    out.bytes += shot.size;
                }
                out.moved.push((source.to_path_buf(), target));
                return Ok(out);
            }
            // Имя заняли, пока мы сверяли: перезапись по умолчанию запрещена
            // (I17), поэтому решает не наша скорость, а выбор человека.
            RenameAttempt::Occupied => match policy {
                ConflictPolicy::Ask => {
                    out.pending = Some(PendingConflict {
                        source: source.to_path_buf(),
                        destination: target,
                        both_dirs: shot.is_dir,
                    });
                    return Ok(out);
                }
                ConflictPolicy::Skip => {
                    out.skipped.push(source.to_path_buf());
                    return Ok(out);
                }
                // «Заменить» и «объединить» — сознательное решение: копия ниже
                // сама разберётся с существующим именем так же, как разбиралась
                // бы, если бы имя было занято с самого начала.
                ConflictPolicy::Overwrite | ConflictPolicy::Merge | ConflictPolicy::KeepBoth => {}
            },
            // Другой том или файловая система без жёстких ссылок: копируем.
            RenameAttempt::NeedsCopy => {}
        }
    }

    let existed = std::fs::symlink_metadata(&target).is_ok() && !same_entry(&shot, &target);
    let overwriting = existed;
    if policy == ConflictPolicy::Merge && shot.is_dir && existed {
        ensure_disjoint_merge(source, &target)?;
    }
    let allow_overwrite = policy == ConflictPolicy::Overwrite;
    // Каталог, которого на месте не было, создаётся первым ребёнком копии — и в отчёте он тоже
    // появляется первым. Иначе прерванное копирование оставляло в назначении дерево, о котором
    // отчёт не знал, и отмена не могла его убрать, не тронув чужого: внутри только наше.
    let created_root = !existed && !moving && shot.is_dir;
    if created_root {
        out.created.push(target.clone());
    }
    let copied = match copy_tree(source, &target, control, &mut out, allow_overwrite) {
        Ok(copied) => copied,
        Err(error) => {
            // Ошибка посреди копии — не «ничего не было»: в `out` уже есть счёт и, главное,
            // остатки (`parts_left`). Отчёт уходит наверх, ошибка приходит вместе с ним.
            report.merge(std::mem::take(&mut out));
            return Err(error);
        }
    };
    if !copied {
        // Отмена посреди копирования: недописанный `.tn-part-*` остаётся видимым.
        report.canceled = true;
        return Ok(out);
    }

    if moving {
        // 6. Проверка источника перед снятием: тот ли элемент, что читали.
        if !shot.still_same() {
            return Err(FsError::Io {
                path: Some(source.to_path_buf()),
                message: "источник изменился во время переноса; не удалён".to_string(),
            });
        }
        // Проверка копии: размер совпал — иначе источник не снимаем.
        if !same_size(&shot, &target) {
            return Err(FsError::Io {
                path: Some(target),
                message: "копия не совпала по размеру; источник сохранён".to_string(),
            });
        }
        if shot.is_dir {
            std::fs::remove_dir_all(source).map_err(|error| FsError::from_io(&error, source))?;
        } else {
            std::fs::remove_file(source).map_err(|error| FsError::from_io(&error, source))?;
        }
    }
    if moving {
        if overwriting && shot.is_dir {
            out.merged.push(target);
        } else {
            if overwriting { out.overwritten.push(target.clone()); }
            out.moved.push((source.to_path_buf(), target));
        }
    } else if overwriting {
        if shot.is_dir {
            // Каталог уже был: внутри теперь и старые файлы, и наши — отменить
            // это, не тронув чужого, нельзя, и мы это честно помечаем.
            out.merged.push(target);
        } else {
            out.overwritten.push(target);
        }
    } else if existed {
        // Сюда попадает «объединить» для папки, которая уже была.
        out.merged.push(target);
    } else if !created_root {
        // Каталог уже назван выше — второй раз его в отчёт не кладём.
        out.created.push(target);
    }
    Ok(out)
}

fn ensure_disjoint_merge(source: &Path, target: &Path) -> Result<(), FsError> {
    let entries = std::fs::read_dir(source).map_err(|e| FsError::from_io(&e, source))?;
    for entry in entries {
        let entry = entry.map_err(|e| FsError::from_io(&e, source))?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        match std::fs::symlink_metadata(&to) {
            Ok(dest) => {
                let src = std::fs::symlink_metadata(&from).map_err(|e| FsError::from_io(&e, &from))?;
                if src.is_dir() && dest.is_dir() { ensure_disjoint_merge(&from, &to)?; }
                else { return Err(FsError::AlreadyExists { path: to }); }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(FsError::from_io(&e, &to)),
        }
    }
    Ok(())
}

/// Канонический вид цели, даже если её ещё нет: родитель есть всегда.
fn canonical_target(target: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(target) {
        return canonical;
    }
    match (target.parent(), target.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map(|parent| parent.join(name))
            .unwrap_or_else(|_| target.to_path_buf()),
        _ => target.to_path_buf(),
    }
}

fn same_entry(shot: &Snapshot, candidate: &Path) -> bool {
    match snapshot(candidate) {
        Ok(other) => other.id == shot.id,
        Err(_) => false,
    }
}

fn same_size(shot: &Snapshot, target: &Path) -> bool {
    if shot.is_symlink {
        return true; // ссылка проверяется по цели, размер не показателен
    }
    match std::fs::metadata(target) {
        // Каталог сверяется видом, а не «чем угодно»: прежде любая цель считалась
        // совпавшей, и перенос снимал источник, даже если копии-каталога не было (аудит 011, A10).
        Ok(meta) if shot.is_dir => meta.is_dir(),
        Ok(meta) => meta.len() == shot.size,
        Err(_) => false,
    }
}

/// Чем кончился быстрый путь переноса внутри тома.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RenameAttempt {
    /// Перенесли.
    Renamed,
    /// Имя назначения занято: перезаписывать нельзя.
    Occupied,
    /// Быстрый путь не годится (другой том, нет поддержки ссылок) — копировать.
    NeedsCopy,
}

/// Перенос внутри тома без перезаписи.
///
/// `std::fs::rename` заменяет существующее имя **молча** — ровно то, что запрещает I17
/// («не перезаписать пришедшее конкурентно»). Поэтому имя занимается атомарно: файл —
/// через `hard_link` (он падает, если имя занято), и только потом источник снимается;
/// та же гарантия, что у публикации копии (`copy_file`). Файловая система без жёстких
/// ссылок (FAT, часть сетевых) отвечает не `AlreadyExists`, а `EPERM`/`ENOTSUP` — тогда
/// честно копируем, а не подменяем имя: «работает, но иногда перезаписывает» хуже отказа.
///
/// Каталог жёсткой ссылкой не занять, а `RENAME_NOREPLACE` в `std` нет (аудит 011, A9).
/// На Unix `rename(2)` молча заменяет **пустой** каталог назначения, поэтому сверка
/// «занято?» до `rename` оставляла окно. Имя занимается тоже атомарно — своим пустым
/// каталогом: `create_dir` эксклюзивен (`AlreadyExists` на занятом имени), а затем `rename`
/// заменяет **наш** placeholder. Если в него за эти микросекунды кто-то успел положить файлы,
/// `rename` ответит «не пуст», и placeholder снимается только пустым (`remove_dir` на
/// непустом падает) — чужое не трогаем. На Windows `rename` поверх существующего каталога
/// не становится сам, поэтому там достаточно сверки.
fn rename_without_overwrite(
    source: &Path,
    target: &Path,
    is_dir: bool,
) -> Result<RenameAttempt, FsError> {
    if is_dir {
        #[cfg(unix)]
        {
            return match std::fs::create_dir(target) {
                Ok(()) => match std::fs::rename(source, target) {
                    Ok(()) => Ok(RenameAttempt::Renamed),
                    Err(error) if is_cross_device(&error) => {
                        let _ = std::fs::remove_dir(target);
                        Ok(RenameAttempt::NeedsCopy)
                    }
                    Err(error) => {
                        let _ = std::fs::remove_dir(target);
                        Err(FsError::from_io(&error, source))
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    Ok(RenameAttempt::Occupied)
                }
                Err(error) => Err(FsError::from_io(&error, target)),
            };
        }
        #[cfg(not(unix))]
        {
            if std::fs::symlink_metadata(target).is_ok() {
                return Ok(RenameAttempt::Occupied);
            }
            return match std::fs::rename(source, target) {
                Ok(()) => Ok(RenameAttempt::Renamed),
                Err(error) if is_cross_device(&error) => Ok(RenameAttempt::NeedsCopy),
                Err(error) => Err(FsError::from_io(&error, source)),
            };
        }
    }
    match std::fs::hard_link(source, target) {
        Ok(()) => {
            std::fs::remove_file(source).map_err(|error| FsError::from_io(&error, source))?;
            Ok(RenameAttempt::Renamed)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(RenameAttempt::Occupied)
        }
        Err(_) => Ok(RenameAttempt::NeedsCopy),
    }
}

fn is_cross_device(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(18) // EXDEV
        || error.kind() == std::io::ErrorKind::CrossesDevices
}

/// Копирует дерево. Файлы публикуются через `.tn-part-*`; каталоги создаются сразу.
/// `false` — операцию отменили.
fn copy_tree(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
) -> Result<bool, FsError> {
    if control.is_cancelled() {
        return Ok(false);
    }
    let shot = snapshot(source)?;

    if shot.is_symlink {
        // Внутрь ссылки не идём: копируем саму ссылку (`FS-SAFETY.md` §7). Прежде здесь стоял
        // `unreachable!`, а паника — потерянная операция (I26): инвариант может нарушить чужой диск
        // (ссылка, исчезнувшая между `snapshot` и разбором), и честный ответ лучше падения.
        let FileId::Symlink { target: link } = shot.id else {
            return Err(FsError::Io {
                path: Some(source.to_path_buf()),
                message: "ссылка без цели: не удалось прочитать, куда она ведёт".to_string(),
            });
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
        }
        if allow_overwrite && std::fs::symlink_metadata(target).is_ok() {
            std::fs::remove_file(target).map_err(|e| FsError::from_io(&e, target))?;
        }
        symlink(&link, target)?;
        report.files += 1;
        control.add_file();
        return Ok(true);
    }

    if shot.is_dir {
        let created = match std::fs::create_dir(target) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(FsError::from_io(&e, target)),
        };
        report.dirs += 1;
        let reader = std::fs::read_dir(source).map_err(|error| FsError::from_io(&error, source))?;
        for child in reader {
            let child = child.map_err(|error| FsError::from_io(&error, source))?;
            if !copy_tree(&child.path(), &target.join(child.file_name()), control, report, allow_overwrite)? {
                return Ok(false);
            }
        }
        // Права каталога — **после** детей, а не до них: у каталога, доступного только на чтение
        // (0555 — диск, чужой архив), копия получила бы права источника сразу и не дала бы записать
        // в себя ни одного ребёнка. У существующего каталога права не трогаем: там лежит и чужое.
        if created {
            let permissions = std::fs::metadata(source)
                .map_err(|e| FsError::from_io(&e, source))?
                .permissions();
            std::fs::set_permissions(target, permissions)
                .map_err(|e| FsError::from_io(&e, target))?;
        }
        return Ok(true);
    }

    if !copy_file(source, target, control, report, allow_overwrite)? {
        return Ok(false);
    }
    report.files += 1;
    report.bytes += shot.size;
    control.add_file();
    Ok(true)
}

/// Копия файла: `.tn-part-*` → `sync_all` → публикация через rename. Отмена посреди записи
/// оставляет временное имя на месте и **называет** его в отчёте (`parts_left`, `FS-SAFETY.md` §1.5).
fn copy_file(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
) -> Result<bool, FsError> {
    let parent = target.parent().ok_or_else(|| FsError::Io {
        path: Some(target.to_path_buf()),
        message: "у назначения нет каталога".to_string(),
    })?;
    std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;

    let (part, complete) = write_part(source, part_path(parent), control, report)?;
    if !complete {
        // Недописанное имя оставляем на месте: решение об удалении — за пользователем.
        report.parts_left.push(part);
        return Ok(false);
    }
    // 5. Публикация.
    if allow_overwrite {
        publish(&part, target)?;
    } else {
        publish_without_overwrite(&part, target)?;
    }
    // Данные уже сброшены (`write_part`), но `rename` durable без сброса **каталога**
    // не становится: после сбоя питания копия могла бы не оказаться в списке (аудит 011, 3.6).
    sync_dir(parent);
    Ok(true)
}

/// Копия одного файла под новым именем, без права перезаписи: «Сохранить как…» в просмотре.
/// Тот же путь, что у копирования панелей (`.tn-part-*`, `sync_all`, публикация без затирания,
/// сброс каталога), только без отчёта и без отмены.
pub fn copy_file_as(source: &Path, target: &Path) -> Result<(), FsError> {
    let mut report = OpReport::default();
    copy_file(source, target, &CancelToken::new(), &mut report, false).map(|_| ())
}

/// Сброс каталога после `rename`/`create` внутри него. Ошибки не важны: не каждая
/// файловая система это умеет (Windows не открывает каталог как файл), а копия уже на месте.
fn sync_dir(dir: &Path) {
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

/// Публикация без перезаписи: занятое имя — отказ, никогда не подмена (`FS-SAFETY.md` §1.1).
///
/// Первый путь — `hard_link` с временного имени: атомарен, на занятом имени отвечает `AlreadyExists`.
/// Второй — для файловых систем без жёстких ссылок (FAT32/exFAT на флешке, CIFS без unix-расширений,
/// часть FUSE), где `link(2)` отвечает `EPERM`/`ENOTSUP`: без него копирование на съёмный носитель
/// не работало бы вовсе. Имя занимается пустым файлом через `create_new` (эксклюзивно — чужое имя не
/// затирается), затем `.tn-part-*` переименовывается поверх **своего** резерва. Плата — более широкое
/// окно отказа: упади процесс между резервом и `rename`, под финальным именем останется пустой файл,
/// а рядом — готовый `.tn-part-*`; источник не тронут, и оба имени видны человеку.
fn publish_without_overwrite(part: &Path, target: &Path) -> Result<(), FsError> {
    match std::fs::hard_link(part, target) {
        Ok(()) => return std::fs::remove_file(part).map_err(|e| FsError::from_io(&e, part)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(part);
            return Err(FsError::from_io(&error, target));
        }
        // Не «занято», а «здесь так нельзя» — второй путь ниже; он ничей объект не заменяет.
        Err(_) => {}
    }
    publish_via_reservation(part, target)
}

/// Резерв имени + `rename` поверх своего резерва: путь для файловых систем без жёстких ссылок.
fn publish_via_reservation(part: &Path, target: &Path) -> Result<(), FsError> {
    let reservation = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target);
    if let Err(error) = reservation {
        let _ = std::fs::remove_file(part);
        return Err(FsError::from_io(&error, target));
    }
    drop(reservation);
    match std::fs::rename(part, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            // Резерв убираем: пустой файл под финальным именем — не копия. `.tn-part-*` остаётся
            // на месте и виден, как любой остаток (`parts_left`).
            let _ = std::fs::remove_file(target);
            Err(FsError::from_io(&error, target))
        }
    }
}

/// Запись источника во временное имя. `cancelled` — проверка отмены перед каждым блоком, вынесена
/// параметром, чтобы звать её детерминированно: иначе гонка «отменил ровно посередине» делала бы
/// тест плавающим.
fn write_part(
    source: &Path,
    part: PathBuf,
    control: &dyn Control,
    report: &mut OpReport,
) -> Result<(PathBuf, bool), FsError> {
    // FIFO под именем источника заблокировал бы `open` навсегда — отказ до него.
    regular_file(source)?;
    let mut input = std::fs::File::open(source).map_err(|error| FsError::from_io(&error, source))?;
    // Временное имя создаётся только эксклюзивно: `File::create` заменил бы чужой
    // файл с таким именем и пошёл бы по подложенной ссылке. Имя предсказуемо,
    // поэтому на редком совпадении берём следующее, а не перезаписываем.
    let (part, mut output) = create_part(&part)?;

    // Любая ошибка ниже оставляет недописанное имя на диске: его видно в панели, и человек
    // должен узнать о нём из отчёта, а не найти сам (`FS-SAFETY.md` §1.5). Ошибка не значит
    // «ничего не осталось».
    macro_rules! leftover {
        ($error:expr) => {{
            report.parts_left.push(part.clone());
            return Err($error);
        }};
    }

    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        if control.is_cancelled() {
            drop(output);
            return Ok((part, false));
        }
        let read = match input.read(&mut buffer) {
            Ok(read) => read,
            Err(error) => leftover!(FsError::from_io(&error, source)),
        };
        if read == 0 {
            break;
        }
        if let Err(error) = output.write_all(&buffer[..read]) {
            leftover!(FsError::from_io(&error, &part));
        }
        // Счётчик двигается после записи блока: прогресс не обгоняет диск.
        control.add_bytes(read as u64);
    }
    // 4. Сброс: без него публикация могла бы показать пустой файл после сбоя питания.
    if let Err(error) = output.sync_all() {
        leftover!(FsError::from_io(&error, &part));
    }
    drop(output);
    // Права источника переносятся до публикации и не молча: копия с чужими
    // правами — это не та копия, которую просили.
    if let Ok(metadata) = std::fs::metadata(source)
        && let Err(error) = std::fs::set_permissions(&part, metadata.permissions())
    {
        leftover!(FsError::from_io(&error, &part));
    }
    Ok((part, true))
}

/// Эксклюзивное создание временного файла: 0600 на Unix, без следования ссылкам.
fn create_part(part: &Path) -> Result<(PathBuf, std::fs::File), FsError> {
    let mut candidate = part.to_path_buf();
    for _ in 0..64 {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let parent = candidate.parent().unwrap_or(Path::new(".")).to_path_buf();
                candidate = part_path(&parent);
            }
            Err(error) => return Err(FsError::from_io(&error, &candidate)),
        }
    }
    Err(FsError::Io {
        path: Some(candidate),
        message: "не удалось занять временное имя для копии".to_string(),
    })
}

/// Подмена назначения готовым временным именем: сначала резерв, потом rename,
/// чтобы сбой посередине не оставил пользователя без старой версии.
fn publish(part: &Path, target: &Path) -> Result<(), FsError> {
    if std::fs::symlink_metadata(target).is_err() {
        return std::fs::rename(part, target).map_err(|error| FsError::from_io(&error, target));
    }
    let parent = target.parent().unwrap_or(Path::new("."));
    let backup = backup_path(parent);
    std::fs::rename(target, &backup).map_err(|error| FsError::from_io(&error, target))?;
    match std::fs::rename(part, target) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(error) => {
            let _ = std::fs::rename(&backup, target);
            let _ = std::fs::remove_file(part);
            Err(FsError::from_io(&error, target))
        }
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> Result<(), FsError> {
    std::os::unix::fs::symlink(target, link).map_err(|error| FsError::from_io(&error, link))
}

#[cfg(not(unix))]
fn symlink(_target: &Path, link: &Path) -> Result<(), FsError> {
    // Windows требует знать, ссылка на файл или на каталог; до M4-полного это
    // честный отказ, а не копия содержимого за спиной пользователя.
    Err(FsError::Io {
        path: Some(link.to_path_buf()),
        message: "копирование символических ссылок на этой платформе не поддержано".to_string(),
    })
}

/// Временное имя операции. Суффикс `tn-part` — наш маркер: такие файлы видно
/// пользователю, и они переживают падение процесса (см. `parts_left`).
fn part_path(parent: &Path) -> PathBuf {
    temporary_path(parent, "part")
}

/// Имя резервной копии старой версии при перезаписи (`publish`). Отдельный суффикс —
/// не `tn-part`: остатки `.tn-part-*` — недописанные копии, и «Убрать остатки» удаляет
/// их по команде человека; старая версия файла — это **чужие данные**, и уборщик не должен
/// видеть их в своём списке (аудит 011, 3.5). Упади процесс между двумя `rename`, старая
/// версия останется под этим именем — узнаваемым и не попадающим ни в один авто-список.
fn backup_path(parent: &Path) -> PathBuf {
    temporary_path(parent, "backup")
}

fn temporary_path(parent: &Path, role: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    loop {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".tn-{role}-{}-{counter}", std::process::id()));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
}

/// Что сказал диск про имя: свободно, занято или не влезает в предел платформы.
enum Slot {
    Free,
    Busy,
    /// `ENAMETOOLONG`: имя длиннее, чем файловая система принимает.
    TooLong,
}

/// Спросить диск про конкретное имя. Отличать «нет такого» от прочих отказов обязательно:
/// `symlink_metadata(..).is_err()` читал как «имя свободно» **любую** ошибку. На пределе длины (255 байт)
/// это давало имя, которое нельзя создать, и «оставить оба» падало `file-name-too-long`; нет прав на
/// каталог — тоже не «свободно».
fn probe(path: &Path) -> Result<Slot, FsError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(Slot::Busy),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Slot::Free),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidFilename => Ok(Slot::TooLong),
        Err(error) => Err(FsError::from_io(&error, path)),
    }
}

/// Свободное имя по правилам «оставить оба»: `report (2).txt`. Если к имени нечего добавить,
/// стебель укорачивается: имя обязано быть таким, чтобы его можно было создать.
pub fn unique_path(dir: &Path, name: &std::ffi::OsStr) -> Result<PathBuf, FsError> {
    let candidate = dir.join(name);
    if let Slot::Free = probe(&candidate)? {
        return Ok(candidate);
    }
    // Имя собирается из байтов, а не из потерянной копии: имя не обязано быть UTF-8 (I18), и
    // «оставить оба» не должно менять его сверх добавленного « (2)» (аудит 011, 3.7).
    let bytes = name_bytes(name);
    let (stem, extension) = match bytes.iter().rposition(|&byte| byte == b'.') {
        Some(at) if at > 0 && at + 1 < bytes.len() => {
            (bytes[..at].to_vec(), Some(bytes[at + 1..].to_vec()))
        }
        _ => (bytes, None),
    };
    let build = |stem: &[u8], suffix: u32| {
        let mut candidate = stem.to_vec();
        candidate.extend_from_slice(format!(" ({suffix})").as_bytes());
        if let Some(extension) = &extension {
            candidate.push(b'.');
            candidate.extend_from_slice(extension);
        }
        dir.join(name_from_bytes(&candidate))
    };
    for suffix in 2..10_000u32 {
        // Стебель укорачивается только под этот суффикс: « (2).txt» длиннее
        // исходного имени, и без запаса имя не создалось бы.
        let mut stem = stem.clone();
        loop {
            match probe(&build(&stem, suffix))? {
                Slot::Free => return Ok(build(&stem, suffix)),
                Slot::Busy => break,
                Slot::TooLong => {
                    if !pop_char(&mut stem) {
                        break;
                    }
                }
            }
        }
        if stem.is_empty() {
            break;
        }
    }
    Err(FsError::Io {
        path: Some(dir.to_path_buf()),
        message: "нет свободного имени".to_string(),
    })
}

/// Байты имени. На Unix это сами байты пути; на Windows имя — WTF-16, которого `std` наружу
/// не показывает, и там остаётся потерянная копия (как было).
#[cfg(unix)]
fn name_bytes(name: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().to_vec()
}

#[cfg(unix)]
fn name_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn name_bytes(name: &std::ffi::OsStr) -> Vec<u8> {
    name.to_string_lossy().into_owned().into_bytes()
}

#[cfg(not(unix))]
fn name_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    std::ffi::OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

/// Убрать с конца один знак: байты-продолжения UTF-8 уходят вместе с ведущим, чтобы укороченное
/// имя не заканчивалось половиной знака. `false` — уже пусто.
fn pop_char(bytes: &mut Vec<u8>) -> bool {
    if bytes.pop().is_none() {
        return false;
    }
    while bytes.last().is_some_and(|byte| (0x80..0xC0).contains(byte)) {
        bytes.pop();
    }
    !bytes.is_empty()
}

// ------------------------------------------------------------ удаление

/// Как удалять (`FS-SAFETY.md` §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    Trash,
    Permanent,
}

/// Удаление. Корзина — по умолчанию; окончательное — только по явному требованию.
///
/// Ошибка на одном из путей не отменяет уже сделанного и **не прячет** его: как в `run_copy`,
/// отчёт возвращается с `error`, и в нём перечислено удалённое. Голый `Err` означал бы, что
/// десять удалённых файлов исчезли из журнала отмены — а из корзины их ещё можно вернуть.
pub fn remove(
    paths: &[PathBuf],
    mode: DeleteMode,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    // Занятый файл — стоп до первого изменения (`FS-SAFETY.md` §6): операция не выполняется
    // вовсе, а не «сколько успели».
    refuse_busy(paths)?;
    let mut report = OpReport::default();
    for path in paths {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        match remove_one(path, mode) {
            Ok(shot) => {
                if shot.is_dir {
                    report.dirs += 1;
                } else {
                    report.files += 1;
                    report.bytes += shot.size;
                }
                report.removed.push(path.clone());
                control.add_file();
            }
            Err(error) if report.items() > 0 => {
                // Сделанное остаётся в отчёте и уходит в журнал отмены.
                report.error = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(report)
}

/// Один путь: снимок (тот ли элемент) и удаление. Снимок возвращается для счёта в отчёте.
fn remove_one(path: &Path, mode: DeleteMode) -> Result<Snapshot, FsError> {
    let shot = snapshot(path)?;
    match mode {
        DeleteMode::Trash => trash::delete(path).map_err(|error| FsError::Io {
            path: Some(path.to_path_buf()),
            message: error.to_string(),
        })?,
        DeleteMode::Permanent => {
            if shot.is_dir && !shot.is_symlink {
                std::fs::remove_dir_all(path).map_err(|error| FsError::from_io(&error, path))?;
            } else {
                std::fs::remove_file(path).map_err(|error| FsError::from_io(&error, path))?;
            }
        }
    }
    Ok(shot)
}

// -------------------------------------------------- создание и переименование

/// Чьи правила имён применять: свои у платформы, но том может быть чужим
/// (`FS-SAFETY.md` §5: правила берутся у места назначения, а не у источника).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameRules {
    Current,
    Windows,
    Unix,
}

impl NameRules {
    fn check(self, name: &str) -> Result<(), FsError> {
        let result = match self {
            NameRules::Current => names::check_name(name),
            NameRules::Windows => names::check_windows_name(name),
            NameRules::Unix => names::check_unix_name(name),
        };
        result.map_err(|problem| FsError::BadName {
            name: name.to_string(),
            problem,
        })
    }
}

/// Создаёт каталог, проверив имя по правилам места назначения.
pub fn create_dir(dir: &Path, name: &str) -> Result<PathBuf, FsError> {
    create_dir_with(dir, name, NameRules::Current)
}

pub fn create_dir_with(dir: &Path, name: &str, rules: NameRules) -> Result<PathBuf, FsError> {
    rules.check(name)?;
    let path = dir.join(name);
    std::fs::create_dir(&path).map_err(|error| FsError::from_io(&error, &path))?;
    Ok(path)
}

/// Создаёт пустой файл, проверив имя.
pub fn create_file(dir: &Path, name: &str) -> Result<PathBuf, FsError> {
    create_file_with(dir, name, NameRules::Current)
}

pub fn create_file_with(dir: &Path, name: &str, rules: NameRules) -> Result<PathBuf, FsError> {
    rules.check(name)?;
    let path = dir.join(name);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| FsError::from_io(&error, &path))?;
    Ok(path)
}

/// Переименование в пределах одного каталога.
/// Отдельный случай — смена только регистра (`README` → `readme`): на регистронезависимой ФС это
/// одна и та же запись, поэтому rename идёт через промежуточное имя, иначе «уже существует».
pub fn rename_in_place(path: &Path, new_name: &str) -> Result<PathBuf, FsError> {
    names::check_name(new_name).map_err(|problem| FsError::BadName {
        name: new_name.to_string(),
        problem,
    })?;
    let dir = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у элемента нет каталога".to_string(),
    })?;
    let target = dir.join(new_name);
    if path == target {
        return Ok(target);
    }
    if let Some(note) = crate::busy::busy_note(path) {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: note,
        });
    }
    let shot = snapshot(path)?;
    if std::fs::symlink_metadata(&target).is_ok() && !same_entry(&shot, &target) {
        return Err(FsError::AlreadyExists { path: target });
    }
    if same_entry(&shot, &target) {
        // Та же запись под другим регистром: уводим в сторону и возвращаем.
        let spare = part_path(dir);
        std::fs::rename(path, &spare).map_err(|error| FsError::from_io(&error, path))?;
        match std::fs::rename(&spare, &target) {
            Ok(()) => return Ok(target),
            Err(error) => {
                let _ = std::fs::rename(&spare, path);
                return Err(FsError::from_io(&error, &target));
            }
        }
    }
    std::fs::rename(path, &target).map_err(|error| FsError::from_io(&error, &target))?;
    Ok(target)
}

/// Сколько файлов и байт предстоит перенести: оценка объёма для прогресса.
/// Считается до старта и в том же потоке, что операция: обходить дерево в потоке интерфейса
/// нельзя (I24). Символические ссылки не разворачиваются — копируем ссылку, а не её цель.
pub fn measure(paths: &[PathBuf]) -> (usize, u64) {
    fn walk(path: &Path, files: &mut usize, bytes: &mut u64) {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return;
        };
        if metadata.is_dir() {
            let Ok(reader) = std::fs::read_dir(path) else {
                return;
            };
            for child in reader.flatten() {
                walk(&child.path(), files, bytes);
            }
            return;
        }
        *files += 1;
        *bytes += metadata.len();
    }

    let mut files = 0;
    let mut bytes = 0;
    for path in paths {
        walk(path, &mut files, &mut bytes);
    }
    (files, bytes)
}

/// Остатки прерванных операций в каталоге: `.tn-part-*` (`FS-SAFETY.md` §1.5).
pub fn leftover_parts(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(reader) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in reader.flatten() {
        let path = entry.path();
        let is_part = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.starts_with(".tn-part-"))
            .unwrap_or(false);
        if is_part {
            found.push(path);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Каталог на тест: уникален и не пересекается с интеграционными тестами.
    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tn-ops-unit-{}-{name}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    /// Тестовый «пульт» операции: считает блоки, байты и файлы и умеет
    /// остановиться на заданном блоке или байте. Ровно тот же путь, что у
    /// `CancelToken`, — просто отмена приходит детерминированно.
    #[derive(Default)]
    struct Probe {
        blocks: AtomicU32,
        stop_after_blocks: Option<u32>,
        bytes: std::sync::atomic::AtomicU64,
        files: AtomicU32,
    }

    impl Probe {
        fn stopping_after(blocks: u32) -> Self {
            Self {
                stop_after_blocks: Some(blocks),
                ..Self::default()
            }
        }

        fn bytes(&self) -> u64 {
            self.bytes.load(Ordering::SeqCst)
        }
    }

    impl Control for Probe {
        fn is_cancelled(&self) -> bool {
            match self.stop_after_blocks {
                Some(limit) => self.blocks.load(Ordering::SeqCst) >= limit,
                None => false,
            }
        }

        fn add_bytes(&self, bytes: u64) {
            self.blocks.fetch_add(1, Ordering::SeqCst);
            self.bytes.fetch_add(bytes, Ordering::SeqCst);
        }

        fn add_file(&self) {
            self.files.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn write_part_stops_on_the_next_block_and_keeps_the_partial_name() {
        let dir = temp_dir("blocks");
        let source = dir.join("big.bin");
        std::fs::write(&source, vec![7u8; 1024 * 1024]).expect("источник");
        let part = dir.join(".tn-part-1-1");

        // Разрешаем два блока, отменяем перед третьим — детерминированно.
        let probe = Probe::stopping_after(2);
        let (part, finished) =
            write_part(&source, part, &probe, &mut OpReport::default()).expect("запись без ошибок");

        assert!(!finished, "отмена видна по результату");
        assert!(part.exists(), "недописанное имя остаётся на месте");
        assert_eq!(
            std::fs::metadata(&part).expect("метаданные").len(),
            2 * 256 * 1024,
            "записано ровно два блока: отмена проверяется перед блоком"
        );
        assert_eq!(
            std::fs::metadata(&source).expect("источник").len(),
            1024 * 1024,
            "источник не тронут"
        );
    }

    #[test]
    fn write_part_finishes_the_whole_file_when_nobody_cancels() {
        let dir = temp_dir("whole");
        let source = dir.join("small.bin");
        std::fs::write(&source, vec![3u8; 300 * 1024]).expect("источник");
        let part = dir.join(".tn-part-2-1");

        let probe = Probe::default();
        let (part, finished) =
            write_part(&source, part, &probe, &mut OpReport::default()).expect("запись без ошибок");
        assert!(finished);
        assert_eq!(probe.bytes(), 300 * 1024, "счётчик дошёл до конца файла");
        assert_eq!(
            std::fs::metadata(&part).expect("метаданные").len(),
            300 * 1024
        );
    }

    #[test]
    fn the_byte_counter_stops_exactly_where_the_part_stops() {
        let dir = temp_dir("progress");
        let source = dir.join("big.bin");
        std::fs::write(&source, vec![9u8; 1024 * 1024]).expect("источник");
        let part = dir.join(".tn-part-9-1");

        // Отмена перед третьим блоком: 512 KiB на диске и столько же в счётчике —
        // иначе прогресс в интерфейсе врал бы про уже сделанное.
        let probe = Probe::stopping_after(2);
        let (part, finished) =
            write_part(&source, part, &probe, &mut OpReport::default()).expect("запись без ошибок");
        assert!(!finished);
        let on_disk = std::fs::metadata(&part).expect("метаданные").len();
        assert_eq!(on_disk, 2 * 256 * 1024);
        assert_eq!(probe.bytes(), on_disk, "счётчик байт не врёт");

        // Полная копия: счётчик равен размеру, файл посчитан один раз.
        let whole = dir.join(".tn-part-9-2");
        let probe = Probe::default();
        assert!(
            write_part(&source, whole, &probe, &mut OpReport::default())
                .expect("запись без ошибок")
                .1
        );
        assert_eq!(probe.bytes(), 1024 * 1024);
    }

    #[test]
    fn measure_counts_files_and_bytes_before_the_operation_starts() {
        let dir = temp_dir("measure");
        std::fs::write(dir.join("a.bin"), vec![0u8; 100]).expect("файл");
        std::fs::create_dir_all(dir.join("sub")).expect("каталог");
        std::fs::write(dir.join("sub/b.bin"), vec![0u8; 250]).expect("файл");

        let (files, bytes) = measure(std::slice::from_ref(&dir));
        assert_eq!(files, 2, "файлы считаются во вложенных каталогах");
        assert_eq!(bytes, 350, "байты — сумма размеров, а не число записей");

        // Исчезнувший источник не мешает оценке остальных.
        let (files, bytes) = measure(&[dir.join("no-such-file"), dir.join("a.bin")]);
        assert_eq!((files, bytes), (1, 100));
    }

    #[test]
    fn copy_counts_files_for_the_queue_but_not_for_the_report_only() {
        let dir = temp_dir("files");
        let source = dir.join("a.bin");
        std::fs::write(&source, vec![1u8; 4096]).expect("источник");
        let destination = dir.join("out");
        std::fs::create_dir_all(&destination).expect("назначение");

        let probe = Probe::default();
        let report = copy(std::slice::from_ref(&source), &destination, ConflictPolicy::Ask, &probe)
            .expect("копия без ошибок");
        assert_eq!(report.files, 1);
        assert_eq!(probe.files.load(Ordering::SeqCst), 1, "файл посчитан и в пульте");
        assert_eq!(probe.bytes(), 4096);
    }

    #[test]
    fn cancelled_copy_names_the_leftover_part_in_the_report() {
        let dir = temp_dir("report");
        let source = dir.join("a.bin");
        let target = dir.join("b.bin");
        std::fs::write(&source, vec![1u8; 512 * 1024]).expect("источник");

        let cancel = CancelToken::new();
        cancel.cancel();
        let mut report = OpReport::default();
        // Уровень файла: вызываем напрямую, потому что `copy()` отсекает отмену
        // ещё до создания временного имени и остатка не будет.
        let finished = copy_file(&source, &target, &cancel, &mut report, false).expect("без ошибок");

        assert!(!finished, "отмена видна по результату");
        assert_eq!(report.parts_left.len(), 1, "остаток назван, а не забыт");
        let part = &report.parts_left[0];
        assert!(part.exists(), "остаток лежит на диске");
        assert!(
            part.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with(".tn-part-"))
                .unwrap_or(false),
            "имя остатка — с нашим маркером: {}",
            part.display()
        );
        assert!(!target.exists(), "недописанное не публикуется");
    }

    /// Второй путь публикации — для файловых систем без жёстких ссылок (FAT32/exFAT на флешке):
    /// без него копирование на съёмный носитель падало на каждом файле (`link(2)` → `EPERM`).
    /// Резерв имени + `rename` поверх своего резерва: готовая копия под финальным именем, ни
    /// резерва, ни `.tn-part-*` рядом не остаётся.
    #[test]
    fn reservation_publishes_the_part_and_leaves_nothing_behind() {
        let dir = temp_dir("reserve-ok");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").expect("временное имя");

        publish_via_reservation(&part, &target).expect("опубликовано");

        assert_eq!(std::fs::read(&target).expect("байты"), b"payload");
        assert!(!part.exists(), "временное имя снято");
    }

    /// Занятое имя второй путь не заменяет — то же обещание, что у `hard_link` (I17).
    #[test]
    fn reservation_refuses_an_occupied_name_and_keeps_the_occupant() {
        let dir = temp_dir("reserve-busy");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").expect("временное имя");
        std::fs::write(&target, b"foreign").expect("чужой файл");

        let result = publish_via_reservation(&part, &target);

        assert!(
            matches!(result, Err(FsError::AlreadyExists { .. })),
            "занятое имя: {result:?}"
        );
        assert_eq!(std::fs::read(&target).expect("байты"), b"foreign", "чужое затёрто");
        assert!(!part.exists(), "временное имя снято и при отказе");
    }

    /// Первый путь (`hard_link`) на этой файловой системе работает — и остаётся первым:
    /// результат тот же, что у второго, чтобы смена пути не меняла поведение.
    #[test]
    fn hard_link_publish_stays_the_default_where_links_exist() {
        let dir = temp_dir("link-ok");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").expect("временное имя");

        publish_without_overwrite(&part, &target).expect("опубликовано");

        assert_eq!(std::fs::read(&target).expect("байты"), b"payload");
        assert!(!part.exists(), "временное имя снято");
    }

    /// Перезапись с резервом: старая версия на время живёт под `.tn-backup-*`, а не под
    /// `.tn-part-*` — иначе «Убрать остатки» видел бы в ней недописанную копию (аудит 011, 3.5).
    #[test]
    fn overwrite_backup_is_never_listed_as_a_leftover_part() {
        let dir = temp_dir("backup-name");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"new").expect("временное имя");
        std::fs::write(&target, b"old").expect("старая версия");

        publish(&part, &target).expect("перезаписано");

        assert_eq!(std::fs::read(&target).expect("байты"), b"new");
        assert!(leftover_parts(&dir).is_empty(), "ни остатков, ни резервов после успеха");
        let backup = backup_path(&dir);
        let named = backup.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        assert!(named.starts_with(".tn-backup-"), "{named}");
    }

    /// Перенос каталога: занятое имя не заменяется, даже пустое (аудит 011, A9), а после
    /// успешного переноса в назначении ровно один каталог — placeholder не остаётся.
    #[test]
    fn moving_a_directory_takes_the_name_atomically_and_never_replaces_an_occupied_one() {
        let dir = temp_dir("move-dir");
        let source = dir.join("from");
        std::fs::create_dir(&source).expect("источник");
        std::fs::write(source.join("a.txt"), b"a").expect("файл в источнике");
        let taken = dir.join("taken");
        std::fs::create_dir(&taken).expect("пустой каталог под целевым именем");

        let attempt = rename_without_overwrite(&source, &taken, true).expect("ответ");
        assert_eq!(attempt, RenameAttempt::Occupied);
        assert!(source.join("a.txt").exists(), "источник не тронут");
        assert!(taken.is_dir(), "пустой каталог-владелец имени остался");

        let free = dir.join("to");
        let attempt = rename_without_overwrite(&source, &free, true).expect("ответ");
        assert_eq!(attempt, RenameAttempt::Renamed);
        assert!(free.join("a.txt").exists(), "каталог переехал со содержимым");
        assert!(!source.exists(), "старого имени нет");
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("каталог теста")
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left.len(), 2, "источник, цель и ничего лишнего: {left:?}");
    }

    /// «Оставить оба» для имени не в UTF-8: добавляется только « (2)», байты имени не портятся (I18).
    #[cfg(unix)]
    #[test]
    fn unique_path_keeps_the_bytes_of_a_non_utf8_name() {
        use std::os::unix::ffi::OsStrExt;
        let dir = temp_dir("unique-bytes");
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        std::fs::write(dir.join(name), b"x").expect("файл с не-UTF-8 именем");

        let unique = unique_path(&dir, name).expect("свободное имя");

        let bytes = unique.file_name().expect("имя").as_bytes();
        assert_eq!(bytes, b"caf\xe9 (2).txt", "байты имени сохранены: {bytes:?}");
        assert!(!unique.exists(), "имя свободно");
    }

    /// Сверка копии каталога — по виду цели: прежде каталог считался «совпавшим» с чем угодно,
    /// и источник снимался без настоящей копии (аудит 011, A10).
    #[test]
    fn a_directory_copy_is_verified_by_kind_not_by_size() {
        let dir = temp_dir("same-size-dir");
        std::fs::create_dir(dir.join("d")).expect("каталог-источник");
        std::fs::write(dir.join("f"), b"").expect("файл-цель");
        let shot = snapshot(&dir.join("d")).expect("снимок каталога");

        assert!(same_size(&shot, &dir.join("d")), "каталог на месте — совпало");
        assert!(!same_size(&shot, &dir.join("f")), "файл вместо каталога — не совпало");
        assert!(!same_size(&shot, &dir.join("missing")), "нет цели — не совпало");
    }
}

// ------------------------------------------------------------------ отмена

/// Что нужно, чтобы вернуть операцию назад. Собирается **из отчёта**, а не из намерения: отчёт —
/// запись о том, что операция действительно сделала, поэтому отменить можно ровно сделанное.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoPlan {
    /// Имя операции, чтобы человек видел, что отменяет (`copy`, `move`, `delete`).
    pub kind: String,
    /// Что появилось и раньше не существовало — это убираем.
    pub created: Vec<PathBuf>,
    /// Что уехало: `(откуда, куда)` — это возвращаем на место.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Что удалено в корзину — это достаём из корзины.
    pub trashed: Vec<PathBuf>,
    /// Что удалено окончательно: вернуть нельзя, и мы это говорим.
    pub permanent: Vec<PathBuf>,
    /// Что залито в чужой каталог или затёрто: вернуть нельзя, не тронув чужого.
    pub merged: Vec<PathBuf>,
    pub overwritten: usize,
    /// Snapshots of outputs; refuse destructive undo after external changes.
    pub guards: Vec<(PathBuf, Vec<Snapshot>)>,
}

impl UndoPlan {
    /// План отмены по отчёту операции. `trash` — была ли корзина (иначе удаление
    /// окончательное, и такие пути попадают в `permanent`).
    pub fn from_report(kind: &str, report: &OpReport, trash: bool) -> Self {
        Self {
            kind: kind.to_string(),
            created: report.created.clone(),
            moved: report.moved.clone(),
            trashed: if trash { report.removed.clone() } else { Vec::new() },
            permanent: if trash { Vec::new() } else { report.removed.clone() },
            merged: report.merged.clone(),
            overwritten: report.overwritten.len(),
            guards: report.created.iter().chain(report.moved.iter().map(|(_, to)| to))
                .filter_map(|path| tree_snapshot(path).ok().map(|entries| (path.clone(), entries))).collect(),
        }
    }

    /// Есть ли что отменять.
    pub fn is_empty(&self) -> bool {
        self.created.is_empty()
            && self.moved.is_empty()
            && self.trashed.is_empty()
            && self.permanent.is_empty()
            && self.merged.is_empty()
            && self.overwritten == 0
    }

    /// Отменится ли операция целиком: всё вернётся, ничего не потеряно.
    pub fn is_complete(&self) -> bool {
        self.permanent.is_empty() && self.merged.is_empty() && self.overwritten == 0
    }

    /// Склеить два плана одной операции, прерванной конфликтом: первая половина
    /// и продолжение — это одна отмена, а не две.
    pub fn merge(&mut self, other: UndoPlan) {
        for path in other.created {
            if !self.created.contains(&path) {
                self.created.push(path);
            }
        }
        for pair in other.moved {
            if !self.moved.contains(&pair) {
                self.moved.push(pair);
            }
        }
        for path in other.trashed {
            if !self.trashed.contains(&path) {
                self.trashed.push(path);
            }
        }
        for path in other.permanent {
            if !self.permanent.contains(&path) {
                self.permanent.push(path);
            }
        }
        for path in other.merged {
            if !self.merged.contains(&path) {
                self.merged.push(path);
            }
        }
        // Планы старой операции склеиваются в новую: имя — последнее.
        self.guards.extend(other.guards);
        self.overwritten += other.overwritten;
        self.kind = other.kind;
    }

    /// Почему отмена будет неполной — одной строкой для статуса, или `None`,
    /// если отменится всё.
    pub fn blocked_note(&self) -> Option<String> {
        if self.permanent.len() == 1 {
            return Some(format!(
                "{} удалён окончательно",
                self.permanent[0].display()
            ));
        }
        if !self.permanent.is_empty() {
            return Some(format!("{} удалено окончательно", self.permanent.len()));
        }
        if !self.merged.is_empty() {
            return Some(format!("{} залито в существующие каталоги", self.merged.len()));
        }
        if self.overwritten > 0 {
            return Some(format!("перезаписано файлов: {}", self.overwritten));
        }
        None
    }

    /// Сколько путей план трогает — для строки состояния.
    pub fn item_count(&self) -> usize {
        self.created.len()
            + self.moved.len()
            + self.trashed.len()
            + self.permanent.len()
            + self.merged.len()
            + self.overwritten
    }
}

// Never follow directory symlinks while checking an undo boundary.
fn tree_snapshot(root: &Path) -> Result<Vec<Snapshot>, FsError> {
    let shot = snapshot(root)?;
    let is_dir = shot.is_dir && !shot.is_symlink;
    let mut result = vec![shot];
    if is_dir {
        let mut children: Vec<PathBuf> = std::fs::read_dir(root)
            .map_err(|e| FsError::from_io(&e, root))?
            .map(|entry| entry.map(|e| e.path())).collect::<Result<_, _>>()
            .map_err(|e| FsError::from_io(&e, root))?;
        children.sort();
        for child in children { result.extend(tree_snapshot(&child)?); }
    }
    Ok(result)
}

fn undo_output_unchanged(plan: &UndoPlan, path: &Path) -> bool {
    plan.guards.iter().find(|(root, _)| root == path)
        .is_some_and(|(_, expected)| tree_snapshot(path).is_ok_and(|now| now == *expected))
}

/// Что вышло из отмены.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub restored: usize,
    pub removed: usize,
    /// Что вернуть не удалось и почему — по одному пути, а не «ошибка вообще».
    pub failed: Vec<(PathBuf, String)>,
}

impl UndoReport {
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Отменяет операцию: возвращает перенесённое, убирает созданное, достаёт из корзины удалённое.
/// Порядок важен — сначала возврат (`moved`), потом удаление созданного: иначе можно снести каталог, в
/// который уже что-то вернули. Что вернуть нельзя (окончательное удаление, «объединить», перезапись) —
/// названные причины в `failed`, а не выдумка и не ошибка отмены.
pub fn undo(plan: &UndoPlan, control: &dyn Control) -> Result<UndoReport, FsError> {
    let mut report = UndoReport::default();
    // `Path::exists` идёт **по ссылке**: у битой символической ссылки он отвечает «нет», хотя запись
    // на диске есть. Спрашиваем про саму запись — иначе отмена переноса оставляла бы её навсегда.
    let present = |path: &Path| std::fs::symlink_metadata(path).is_ok();

    for (from, to) in plan.moved.iter().rev() {
        if control.is_cancelled() {
            report.failed.push((to.clone(), "undo canceled".to_string()));
            return Ok(report);
        }
        if !undo_output_unchanged(plan, to) {
            report.failed.push((to.clone(), "output changed or уже нет; not touched".to_string()));
            continue;
        }
        if !present(to) {
            report.failed.push((to.clone(), "уже нет на новом месте".to_string()));
            continue;
        }
        if present(from) {
            report.failed.push((from.clone(), "исходное место занято".to_string()));
            continue;
        }
        if let Some(parent) = from.parent()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
        }
        match std::fs::rename(to, from) {
            Ok(()) => {
                report.restored += 1;
                control.add_file();
            }
            Err(error) if is_cross_device(&error) && from.file_name() == to.file_name() => {
                let parent = from.parent().unwrap_or(Path::new("."));
                match move_entries(std::slice::from_ref(to), parent, ConflictPolicy::Ask, control) {
                    Ok(result) if result.pending.is_none() && !result.canceled && result.error.is_none() => { report.restored += 1; },
                    Ok(_) => report.failed.push((to.clone(), "cross-device undo incomplete".to_string())),
                    Err(error) => report.failed.push((to.clone(), error.to_string())),
                }
            }
            Err(error) => report.failed.push((to.clone(), error.to_string())),
        }
    }

    for path in plan.created.iter().rev() {
        if control.is_cancelled() {
            report.failed.push((path.clone(), "undo canceled".to_string()));
            return Ok(report);
        }
        if !undo_output_unchanged(plan, path) {
            report.failed.push((path.clone(), "output changed or уже нет; not touched".to_string()));
            continue;
        }
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                match std::fs::remove_dir_all(path) {
                    Ok(()) => {
                        report.removed += 1;
                        control.add_file();
                    }
                    Err(error) => report.failed.push((path.clone(), error.to_string())),
                }
            }
            Ok(_) => match std::fs::remove_file(path) {
                Ok(()) => {
                    report.removed += 1;
                    control.add_file();
                }
                Err(error) => report.failed.push((path.clone(), error.to_string())),
            },
            Err(_) => report
                .failed
                .push((path.clone(), "уже нет на новом месте".to_string())),
        }
    }

    restore_from_trash(&plan.trashed, control, &mut report);

    for path in &plan.permanent {
        report
            .failed
            .push((path.clone(), "удалено окончательно; вернуть нельзя".to_string()));
    }
    for path in &plan.merged {
        report.failed.push((
            path.clone(),
            "залито в существующий каталог; отмена тронула бы чужое".to_string(),
        ));
    }
    if plan.overwritten > 0 {
        report.failed.push((
            PathBuf::new(),
            format!("перезаписано элементов: {} — прежние не вернуть", plan.overwritten),
        ));
    }

    Ok(report)
}

/// Достаёт из корзины то, что туда положили. Ищем по исходному пути и берём
/// самое свежее совпадение: два файла с одним именем в одной папке в корзине
/// различимы только временем.
fn restore_from_trash(paths: &[PathBuf], control: &dyn Control, report: &mut UndoReport) {
    if paths.is_empty() {
        return;
    }
    let items = match trash::os_limited::list() {
        Ok(items) => items,
        Err(error) => {
            for path in paths {
                report
                    .failed
                    .push((path.clone(), format!("корзина недоступна: {error}")));
            }
            return;
        }
    };
    for path in paths {
        if control.is_cancelled() {
            return;
        }
        let Some(name) = path.file_name().map(|name| name.to_os_string()) else {
            report.failed.push((path.clone(), "у пути нет имени".to_string()));
            continue;
        };
        let parent = path.parent().map(Path::to_path_buf);
        let found = items
            .iter()
            .filter(|item| {
                item.name == name
                    && parent
                        .as_ref()
                        .map(|parent| item.original_parent == *parent)
                        .unwrap_or(true)
            })
            .max_by_key(|item| item.time_deleted)
            .cloned();
        match found {
            Some(item) => match trash::os_limited::restore_all([item]) {
                Ok(()) => {
                    report.restored += 1;
                    control.add_file();
                }
                Err(error) => report.failed.push((path.clone(), error.to_string())),
            },
            None => report
                .failed
                .push((path.clone(), "в корзине не нашлось".to_string())),
        }
    }
}
