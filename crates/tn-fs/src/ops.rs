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
            Err(error) if report.items() > 0 => { report.error = Some(error); return Ok(report); },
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
    let copied = copy_tree(source, &target, control, &mut out, allow_overwrite)?;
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
    } else {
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
        Ok(meta) => shot.is_dir || meta.len() == shot.size,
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
/// та же гарантия, что у публикации копии (`copy_file`). Каталог жёсткой ссылкой не
/// занять (`RENAME_NOREPLACE` в `std` нет, `libc` проект не тянет) — для него остаётся
/// сверка до `rename`: окно уже, но не закрыто, и это записано здесь, чтобы никто не
/// считал его закрытым. Файловая система без жёстких ссылок (FAT, часть сетевых)
/// отвечает не `AlreadyExists`, а `EPERM`/`ENOTSUP` — тогда честно копируем, а не
/// подменяем имя: «работает, но иногда перезаписывает» хуже отказа.
fn rename_without_overwrite(
    source: &Path,
    target: &Path,
    is_dir: bool,
) -> Result<RenameAttempt, FsError> {
    if is_dir {
        if std::fs::symlink_metadata(target).is_ok() {
            return Ok(RenameAttempt::Occupied);
        }
        return match std::fs::rename(source, target) {
            Ok(()) => Ok(RenameAttempt::Renamed),
            Err(error) if is_cross_device(&error) => Ok(RenameAttempt::NeedsCopy),
            Err(error) => Err(FsError::from_io(&error, source)),
        };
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

    let (part, complete) = write_part(source, part_path(parent), control)?;
    if !complete {
        // Недописанное имя оставляем на месте: решение об удалении — за пользователем.
        report.parts_left.push(part);
        return Ok(false);
    }
    // 5. Публикация.
    if allow_overwrite {
        publish(&part, target)?;
    } else {
        // Hard-link creation is atomic and fails if the final name is occupied.
        // On filesystems without hard links fail closed, never fall back to replacing rename.
        if let Err(error) = std::fs::hard_link(&part, target) {
            let _ = std::fs::remove_file(&part);
            return Err(FsError::from_io(&error, target));
        }
        std::fs::remove_file(&part).map_err(|e| FsError::from_io(&e, &part))?;
    }
    Ok(true)
}

/// Запись источника во временное имя. `cancelled` — проверка отмены перед каждым блоком, вынесена
/// параметром, чтобы звать её детерминированно: иначе гонка «отменил ровно посередине» делала бы
/// тест плавающим.
fn write_part(
    source: &Path,
    part: PathBuf,
    control: &dyn Control,
) -> Result<(PathBuf, bool), FsError> {
    let mut input = std::fs::File::open(source).map_err(|error| FsError::from_io(&error, source))?;
    // Временное имя создаётся только эксклюзивно: `File::create` заменил бы чужой
    // файл с таким именем и пошёл бы по подложенной ссылке. Имя предсказуемо,
    // поэтому на редком совпадении берём следующее, а не перезаписываем.
    let (part, mut output) = create_part(&part)?;

    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        if control.is_cancelled() {
            drop(output);
            return Ok((part, false));
        }
        let read = input
            .read(&mut buffer)
            .map_err(|error| FsError::from_io(&error, source))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| FsError::from_io(&error, &part))?;
        // Счётчик двигается после записи блока: прогресс не обгоняет диск.
        control.add_bytes(read as u64);
    }
    // 4. Сброс: без него публикация могла бы показать пустой файл после сбоя питания.
    output
        .sync_all()
        .map_err(|error| FsError::from_io(&error, &part))?;
    drop(output);
    // Права источника переносятся до публикации и не молча: копия с чужими
    // правами — это не та копия, которую просили.
    if let Ok(metadata) = std::fs::metadata(source) {
        std::fs::set_permissions(&part, metadata.permissions())
            .map_err(|error| FsError::from_io(&error, &part))?;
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
    let backup = part_path(parent);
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
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    loop {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".tn-part-{}-{counter}",
            std::process::id()
        ));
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
    let name = name.to_string_lossy();
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            (stem.to_string(), Some(extension.to_string()))
        }
        _ => (name.into_owned(), None),
    };
    let build = |stem: &str, suffix: u32| match &extension {
        Some(extension) => dir.join(format!("{stem} ({suffix}).{extension}")),
        None => dir.join(format!("{stem} ({suffix})")),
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
                    if stem.pop().is_none() {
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

// ------------------------------------------------------------ удаление

/// Как удалять (`FS-SAFETY.md` §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    Trash,
    Permanent,
}

/// Удаление. Корзина — по умолчанию; окончательное — только по явному требованию.
pub fn remove(
    paths: &[PathBuf],
    mode: DeleteMode,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    refuse_busy(paths)?;
    let mut report = OpReport::default();
    for path in paths {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        let shot = snapshot(path)?;
        match mode {
            DeleteMode::Trash => trash::delete(path).map_err(|error| FsError::Io {
                path: Some(path.clone()),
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
        if shot.is_dir {
            report.dirs += 1;
        } else {
            report.files += 1;
            report.bytes += shot.size;
        }
        report.removed.push(path.clone());
        control.add_file();
    }
    Ok(report)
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
        let (part, finished) = write_part(&source, part, &probe).expect("запись без ошибок");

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
        let (part, finished) = write_part(&source, part, &probe).expect("запись без ошибок");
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
        let (part, finished) = write_part(&source, part, &probe).expect("запись без ошибок");
        assert!(!finished);
        let on_disk = std::fs::metadata(&part).expect("метаданные").len();
        assert_eq!(on_disk, 2 * 256 * 1024);
        assert_eq!(probe.bytes(), on_disk, "счётчик байт не врёт");

        // Полная копия: счётчик равен размеру, файл посчитан один раз.
        let whole = dir.join(".tn-part-9-2");
        let probe = Probe::default();
        assert!(write_part(&source, whole, &probe).expect("запись без ошибок").1);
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
