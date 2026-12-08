//! Операции, меняющие диск: копирование, перенос, удаление, создание, переименование.
//!
//! Порядок шагов и гарантии — `docs/FS-SAFETY.md`. Что легко потерять при правке:
//! копия публикуется только целиком (`.tn-part-*` → `sync_all` → `rename`); занятое
//! назначение не затирается молча (сначала резерв, потом подмена); перенос — `rename`,
//! при недоступном атомарном переносе — копия с частичным итогом, источник остаётся;
//! элементы сверяются по идентичности (`dev+ino`, иначе время рождения и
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

    /// Начало обработки очередного файла: путь и полный размер в байтах.
    fn start_file(&self, path: &Path, size: u64) {
        let _ = (path, size);
    }

    /// Один элемент опубликован целиком.
    fn add_file(&self) {}
}

/// Для копирующего переноса обычного файла публикация копии не означает завершения переноса.
/// Прогресс байтов и отмена не задерживаются; событие завершённого файла не отправляется.
struct MoveFileControl<'a>(&'a dyn Control);
impl Control for MoveFileControl<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
    fn add_bytes(&self, bytes: u64) {
        self.0.add_bytes(bytes);
    }
    fn start_file(&self, path: &Path, size: u64) {
        self.0.start_file(path, size);
    }
}

/// Идентичность элемента по `FS-SAFETY.md` §3: на Unix — устройство и inode,
/// иначе — время рождения, а если его нет, то размер и время изменения.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileId {
    Inode {
        device: u64,
        inode: u64,
    },
    /// Windows: том и файловый индекс из дескриптора. Это тот же элемент после `rename`,
    /// поэтому резерв и опубликованное имя сверяются без опоры на путь.
    #[cfg(windows)]
    Windows {
        volume: u64,
        index: u128,
    },
    /// Windows: канонический путь. Время создания и размер у двух каталогов,
    /// созданных подряд, совпадают, а путь — нет; он же нормализует регистр,
    /// поэтому смена `README` → `readme` остаётся той же записью.
    Path(PathBuf),
    Fallback {
        created: Option<std::time::SystemTime>,
        size: u64,
        modified: Option<std::time::SystemTime>,
    },
}

impl FileId {
    pub(crate) fn identifies_entry(&self) -> bool {
        match self {
            Self::Inode { .. } => true,
            #[cfg(windows)]
            Self::Windows { .. } => true,
            Self::Path(_) | Self::Fallback { .. } => false,
        }
    }

    /// Windows-индекс переживает `rename` и не зависит от пути. У inode время рождения
    /// остаётся второй линией: inode может быть переиспользован после удаления.
    fn survives_rename_without_birth_time(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Windows { .. } => true,
            Self::Inode { .. } | Self::Path(_) | Self::Fallback { .. } => false,
        }
    }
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
    /// Время рождения записи, если ФС его отдаёт. На Windows идентичность — путь, и без этого
    /// поля файл, подставленный по тому же пути с теми же размером и временем изменения, проходил
    /// Сверку. На Unix это вторая линия: `dev`+`ino` и так различают записи.
    pub created: Option<std::time::SystemTime>,
}

/// Идентичность записи. У ссылки это **сама ссылка** (её `dev`/`ino` из `symlink_metadata`), а не
/// то, куда она ведёт: две разные ссылки на один файл — две записи, и путать их значит копировать
/// «одну» из них и затирать другую. Цель читается там, где нужна, — `read_link`.
#[cfg(unix)]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    use std::os::unix::fs::MetadataExt;
    let _ = path;
    FileId::Inode {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

#[cfg(windows)]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    if metadata.file_type().is_symlink() {
        // Как и на Unix: личность — запись, а не цель. `canonicalize` развернул бы ссылку, и две
        // разные ссылки на один файл стали бы «одним элементом».
        return FileId::Path(absolute(path));
    }
    // Время создания и размер у двух каталогов, созданных подряд, совпадают,
    // поэтому на Windows личность — том и файловый индекс из дескриптора. Путь
    // после `rename` меняется, а индекс остаётся тем же, поэтому резерв и
    // опубликованное имя можно сверять и после переноса.
    match file_id::get_file_id(path) {
        Ok(file_id::FileId::HighRes {
            volume_serial_number,
            file_id,
        }) => FileId::Windows {
            volume: volume_serial_number,
            index: file_id,
        },
        Ok(file_id::FileId::LowRes {
            volume_serial_number,
            file_index,
        }) => FileId::Windows {
            volume: u64::from(volume_serial_number),
            index: u128::from(file_index),
        },
        Ok(file_id::FileId::Inode {
            device_id,
            inode_number,
        }) => FileId::Inode {
            device: device_id,
            inode: inode_number,
        },
        Err(_) => fallback_id(metadata),
    }
}

#[cfg(not(any(unix, windows)))]
fn file_id(metadata: &std::fs::Metadata, path: &Path) -> FileId {
    let _ = path;
    fallback_id(metadata)
}

/// Путь без разворота ссылки: `canonicalize` пошёл бы по ссылке и вернул цель.
#[cfg(windows)]
fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|dir| dir.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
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
    Ok(snapshot_from_metadata(path, &metadata))
}

/// Снимок уже открытого дескриптора: позволяет сверить объект, который реально читаем,
/// с выбранной записью, не полагаясь только на повторную проверку пути.
pub(crate) fn snapshot_from_metadata(path: &Path, metadata: &std::fs::Metadata) -> Snapshot {
    Snapshot {
        path: path.to_path_buf(),
        is_dir: metadata.is_dir(),
        is_symlink: metadata.file_type().is_symlink(),
        size: metadata.len(),
        id: file_id(metadata, path),
        modified: metadata.modified().ok(),
        created: metadata.created().ok(),
    }
}

/// Снимок после закрытия дескриптора: Windows может обновить время изменения уже на `close`,
/// поэтому снимок, взятый с открытого файла, сравнивать с путём после публикации нельзя.
/// Тождество записи и размер при этом обязаны совпасть — иначе путь подменили.
pub(crate) fn snapshot_closed(path: &Path, before: &Snapshot) -> Result<Snapshot, FsError> {
    let after = snapshot(path)?;
    if before.id != after.id
        || before.is_dir != after.is_dir
        || before.is_symlink != after.is_symlink
        || before.size != after.size
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    Ok(after)
}

impl Snapshot {
    /// Тот ли это ещё элемент: файл могли подменить, пока мы работали.
    pub fn still_same(&self) -> bool {
        match snapshot(&self.path) {
            Ok(now) => self.same_element(&now),
            Err(_) => false,
        }
    }

    /// Сверка двух снимков: идентичность (inode/путь), размер и время. Имя в счёт не идёт —
    /// оно у снимка ровно одно и то же, а подменить файл под ним может кто угодно.
    pub fn same_element(&self, now: &Snapshot) -> bool {
        // Время рождения сравнивается, только когда его знают оба снимка: на части ФС его нет
        // вовсе, и требовать его значило бы отказывать в работе на пустом месте.
        // Windows-индекс уже доказывает тождество, а NTFS может подправить время рождения
        // на `rename`; у inode время рождения остаётся второй линией (inode переиспользуют).
        let same_birth = self.id.survives_rename_without_birth_time()
            || self
                .created
                .zip(now.created)
                .is_none_or(|(was, is)| was == is);
        self.id == now.id
            && self.is_dir == now.is_dir
            && self.is_symlink == now.is_symlink
            && self.size == now.size
            && self.modified == now.modified
            && same_birth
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
    /// Что именно стояло в назначении, когда человек отвечал. Ответ «заменить» относится к **этому**
    /// элементу, а не к тому, что окажется по пути позже: расхождение — отказ.
    pub seen: Option<Snapshot>,
}

/// Конфликт нельзя отдавать на подтверждение без снимка назначения: иначе ответ на него
/// мог бы разрешить замену произвольной новой записи по тому же пути.
fn pending_conflict(
    source: &Path,
    shot: &Snapshot,
    target: &Path,
) -> Result<PendingConflict, FsError> {
    let seen = snapshot(target)?;
    Ok(PendingConflict {
        source: source.to_path_buf(),
        destination: target.to_path_buf(),
        both_dirs: shot.is_dir && !shot.is_symlink && seen.is_dir && !seen.is_symlink,
        seen: Some(seen),
    })
}

/// Что человек подтвердил к удалению: запись и, если это каталог, **всё его дерево**.
///
/// Сверки одного корня мало: создание файла во вложенном каталоге не меняет ни размер, ни время
/// корня, а `remove_dir_all` унёс бы и его — файл, которого человек не видел.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmed {
    pub path: PathBuf,
    pub shot: Snapshot,
    /// Дерево на момент подтверждения; `None` — элемент не каталог (или это ссылка).
    pub tree: Option<Vec<Snapshot>>,
}

/// Подтвердить элемент к удалению: снимок записи и, для каталога, обход всего дерева.
pub fn confirm(path: &Path) -> Result<Confirmed, FsError> {
    let shot = snapshot(path)?;
    let tree = if shot.is_dir && !shot.is_symlink {
        Some(tree_snapshot(path)?)
    } else {
        None
    };
    Ok(Confirmed {
        path: path.to_path_buf(),
        shot,
        tree,
    })
}

/// Насколько строго проверять копию после записи.
///
/// `Off` — поведение прежних версий: «запись не вернула ошибку» значит «скопировано». Опция
/// существует потому, что молчаливая порча (диск, обрыв питания, ФС) даёт «успех» и испорченный
/// файл; но включать её всегда нельзя — это второе чтение каждого файла на каждой копии.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VerifyMode {
    /// Не проверять: так остаётся и по умолчанию.
    #[default]
    Off,
    /// Размер: дёшево и ловит большинство случаев.
    Size,
    /// Размер и CRC-32 — для обычных копий.
    SizeCrc32,
    /// Размер и SHA-256 — для важных файлов.
    SizeSha256,
}

impl VerifyMode {
    /// Разбор подписи протокола и меню: одна грамматика на все двери.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "off" | "" => Some(VerifyMode::Off),
            "size" => Some(VerifyMode::Size),
            "crc32" | "size-crc32" => Some(VerifyMode::SizeCrc32),
            "sha256" | "sha-256" | "size-sha256" => Some(VerifyMode::SizeSha256),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            VerifyMode::Off => "off",
            VerifyMode::Size => "size",
            VerifyMode::SizeCrc32 => "size-crc32",
            VerifyMode::SizeSha256 => "size-sha256",
        }
    }

    /// Включена ли проверка: `false` — ни одного лишнего чтения и ни одного лишнего байта в отчёте.
    pub fn on(self) -> bool {
        self != VerifyMode::Off
    }

    /// Следующий режим по кругу: `off → size → size-crc32 → size-sha256 → off`.
    ///
    /// Порядок — цена проверки: сначала ничего, потом размер, потом размер с CRC, потом
    /// размер с SHA-256. Перебор нужен, когда режим включают из окна клавишей, а не пишут
    /// именем в протоколе: одно нажатие двигает на один шаг, и человек видит,
    /// что стало, а не угадывает имя у агента.
    pub fn next(self) -> Self {
        match self {
            VerifyMode::Off => VerifyMode::Size,
            VerifyMode::Size => VerifyMode::SizeCrc32,
            VerifyMode::SizeCrc32 => VerifyMode::SizeSha256,
            VerifyMode::SizeSha256 => VerifyMode::Off,
        }
    }
}

/// Что именно не сошлось при проверке копии: одно поле вместо свободного текста — по нему можно
/// ответить машиной, а не пересказом.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyWhat {
    Size { written: u64, stored: u64 },
    Crc32 { written: String, stored: String },
    Sha256 { written: String, stored: String },
}

impl VerifyWhat {
    pub fn id(&self) -> &'static str {
        match self {
            VerifyWhat::Size { .. } => "size",
            VerifyWhat::Crc32 { .. } => "crc32",
            VerifyWhat::Sha256 { .. } => "sha256",
        }
    }

    /// Текст для человека: что прочитали и что нашли на диске.
    pub fn text(&self) -> String {
        match self {
            VerifyWhat::Size { written, stored } => {
                format!("размер: прочитано {written}, на диске {stored}")
            }
            VerifyWhat::Crc32 { written, stored } => {
                format!("CRC-32: прочитано {written}, на диске {stored}")
            }
            VerifyWhat::Sha256 { written, stored } => {
                format!("SHA-256: прочитано {written}, на диске {stored}")
            }
        }
    }
}

/// Расхождение проверки: путь и что не сошлось.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyFailure {
    pub path: PathBuf,
    pub what: VerifyWhat,
}

/// Итог операции: что сделано, что пропущено, что осталось на диске.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpReport {
    /// Ошибка после частичного результата: сделанное перечислено ниже полями отчёта.
    pub error: Option<FsError>,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub skipped: Vec<PathBuf>,
    pub overwritten: Vec<PathBuf>,
    pub pending: Option<PendingConflict>,
    pub canceled: bool,
    /// Недописанные временные имена, которые мы намеренно не убрали: их видно
    /// пользователю, и удаление требует явного подтверждения (`FS-SAFETY.md` §1.5).
    pub parts_left: Vec<PathBuf>,
    /// Что появилось в месте назначения целиком и раньше не существовало: это наше,
    /// и отчёт обязан назвать это по имени.
    pub created: Vec<PathBuf>,
    /// Что уехало с исходного места: `(откуда, куда)` — по этому видно обратный путь.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Что удалено: пути на исходном месте. В корзину — вернуть можно, окончательно — нет.
    pub removed: Vec<PathBuf>,
    /// Пути с неопределённым итогом изменения (например, после ошибки удаления или
    /// непроверенного переноса). Они не включаются в подтверждённое `removed`/`moved`.
    pub possibly_changed: Vec<PathBuf>,
    /// Что залито в **уже существующий** каталог («объединить»): отмена за это не
    /// берётся, потому что внутри лежит и чужое, и наше.
    pub merged: Vec<PathBuf>,
    /// Оговорки к сделанному: «полнота не подтверждена», «ссылки разъединены». Не ошибки — но и не
    /// повод говорить «готово» без них. Текст один, собирается в `summary`.
    pub notes: Vec<String>,
    /// Проверки копии, которые не сошлись. Публикации при этом не было, а остаток назван
    /// в `parts_left`: «не проверено» и «не совпало» — разные ответы, и оба видны.
    pub verify_failed: Vec<VerifyFailure>,
}

/// Чем кончилась операция — одним словом и **в одном месте**. Раньше «завершено / прервано /
/// частично» каждый потребитель выводил сам из `canceled` + `error` + `items()`, и правила расходились
/// молча: панель говорила «отменено», отчёт — «ничего не сделано».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpState {
    /// Сделано всё, что задумано: ни ошибки, ни остатка на диске, ни отмены.
    Done,
    /// Прервано человеком до конца; остатка на диске нет.
    Canceled,
    /// Ошибка на первом же шаге: не сделано ничего, и это надо сказать прямо, а не «завершено».
    Failed,
    /// Часть сделана либо могла измениться, но точный итог неизвестен; пути названы в `OpReport`.
    Partial,
}

impl OpReport {
    pub fn items(&self) -> usize {
        self.files + self.dirs
    }

    // Имена могут появиться до счётчиков: например, корень создан, а чтение источника уже не удалось.
    fn has_effects(&self) -> bool {
        self.items() > 0
            || !self.parts_left.is_empty()
            || !self.created.is_empty()
            || !self.moved.is_empty()
            || !self.removed.is_empty()
            || !self.possibly_changed.is_empty()
            || !self.overwritten.is_empty()
            || !self.merged.is_empty()
    }

    /// Итог операции: панель, окно отчёта, протокол и строка статуса берут его **здесь**, а не считают
    /// сами. `Partial` — при ошибке после сделанного или названного результата,
    /// включая созданное до счётчиков имя и `parts_left`; ошибка без следов — `Failed`.
    pub fn state(&self) -> OpState {
        let leftovers = !self.parts_left.is_empty();
        if self.error.is_some() {
            return if self.has_effects() {
                OpState::Partial
            } else {
                OpState::Failed
            };
        }
        // Остаток без ошибки и без отмены — тоже неполный итог: файл на диске есть, обещать «всё» нельзя.
        if leftovers {
            return OpState::Partial;
        }
        if self.canceled {
            return if self.has_effects() {
                OpState::Partial
            } else {
                OpState::Canceled
            };
        }
        OpState::Done
    }

    /// Одна сборка текста итога: `<код>: <текст>; сделано: N, осталось: <путь>`.
    /// `None` — операция закончилась так, как задумано, и говорить нечего.
    ///
    /// Сделано называется **до** причины отказа: человек читает строку слева направо, и «сколько
    /// успело» — первое, что он ищет.
    pub fn summary(&self) -> Option<String> {
        let done = match self.items() {
            0 => None,
            count => Some(count),
        };
        let done_tail = match done {
            Some(count) => format!(", сделано: {count}"),
            None => String::new(),
        };
        let left = self
            .parts_left
            .first()
            .map(|part| format!(", осталось: {}", part.display()))
            .unwrap_or_default();
        // Оговорки могут относиться к уже выполненному шагу: последующая ошибка или вопрос
        // не должны прятать путь оставшегося резерва.
        let uncertain_tail = self
            .possibly_changed
            .iter()
            .map(|path| {
                format!(
                    "; результат изменения неизвестен, проверьте {}",
                    path.display()
                )
            })
            .collect::<String>();
        let notes_tail = if self.notes.is_empty() {
            String::new()
        } else {
            format!("; {}", self.notes.join("; "))
        };
        // «Создано» называют только там, где счётчик пуст: иначе созданное уже названо в счёте.
        let created = if self.items() == 0 {
            self.created
                .first()
                .map(|path| format!(", создано: {}", path.display()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        if let Some(error) = &self.error {
            return Some(format!(
                "{}{done_tail}{created}{left}{uncertain_tail}{notes_tail}",
                error.wire()
            ));
        }
        if let Some(pending) = &self.pending {
            return Some(format!(
                "needs-decision: {}{notes_tail}",
                pending.destination.display()
            ));
        }
        if self.canceled {
            return Some(format!("canceled{done_tail}{created}{left}{notes_tail}"));
        }
        if !self.parts_left.is_empty() {
            return Some(format!("parts-left{left}{notes_tail}"));
        }
        // Всё сделано, но сказать есть что: оговорка — не ошибка, и она называется.
        if !self.notes.is_empty() {
            return Some(self.notes.join("; "));
        }
        None
    }

    /// Назвать путь один раз: отчёт идёт по дереву и по верхнему уровню одновременно, и без
    /// этой проверки необратимое («перезаписано») называлось бы дважды.
    /// Оговорку не дублируем: один и тот же текст про «осталось» не должен повторяться.
    fn name_once_note(list: &mut Vec<String>, note: &str) {
        if !list.iter().any(|one| one == note) {
            list.push(note.to_string());
        }
    }

    fn name_once(list: &mut Vec<PathBuf>, path: &Path) {
        if !list.iter().any(|seen| seen == path) {
            list.push(path.to_path_buf());
        }
    }

    fn merge(&mut self, other: OpReport) {
        if other.error.is_some() {
            self.error = other.error;
        }
        self.files += other.files;
        self.dirs += other.dirs;
        self.bytes += other.bytes;
        self.canceled |= other.canceled;
        self.skipped.extend(other.skipped);
        self.overwritten.extend(other.overwritten);
        self.parts_left.extend(other.parts_left);
        self.created.extend(other.created);
        self.moved.extend(other.moved);
        self.removed.extend(other.removed);
        self.possibly_changed.extend(other.possibly_changed);
        self.merged.extend(other.merged);
        self.notes.extend(other.notes);
        self.verify_failed.extend(other.verify_failed);
        if other.pending.is_some() {
            self.pending = other.pending;
        }
    }
}

// копирование

/// Обычный файл — или отказ **до** открытия. FIFO, сокет и устройство `File::open` блокирует
/// без таймаута и мимо всякой проверки отмены: поток (а с ним однозадачная очередь или окно)
/// вставал бы навсегда. Ссылки разворачиваются: ссылка на обычный файл — обычный файл. Каталог
/// здесь тоже отказ — у него свой путь (`read_dir`), а не чтение байтов.
pub fn regular_file(path: &Path) -> Result<std::fs::Metadata, FsError> {
    let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    ensure_regular_file(&metadata, path)?;
    Ok(metadata)
}

/// Каталог и не-обычный файл — отказ с именем проверяемого пути (не разрешённого).
fn ensure_regular_file(metadata: &std::fs::Metadata, path: &Path) -> Result<(), FsError> {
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
    Ok(())
}

/// На Linux чтение закрепляется за проверенным обычным файлом, не открывая подменённые
/// FIFO или устройства. procfs тоже проверяется и удерживается за дескриптор.
#[cfg(target_os = "linux")]
pub(crate) fn open_regular_for_copy(path: &Path) -> Result<std::fs::File, FsError> {
    open_regular_for_copy_with(path, || {})
}

#[cfg(target_os = "linux")]
fn open_regular_for_copy_with(
    path: &Path,
    before_open: impl FnOnce(),
) -> Result<std::fs::File, FsError> {
    // Поддерживаем источники-ссылки, используемые просмотрщиком: фиксируем разрешённый путь.
    let resolved = std::fs::canonicalize(path).map_err(|error| FsError::from_io(&error, path))?;
    let metadata =
        std::fs::symlink_metadata(&resolved).map_err(|error| FsError::from_io(&error, path))?;
    ensure_regular_file(&metadata, path)?;
    let expected = snapshot_from_metadata(&resolved, &metadata);
    open_regular_snapshot_with(&expected, path, before_open)
}

#[cfg(target_os = "linux")]
fn open_regular_snapshot_with(
    expected: &Snapshot,
    display: &Path,
    before_open: impl FnOnce(),
) -> Result<std::fs::File, FsError> {
    open_regular_snapshot_access(expected, display, before_open, rustix::fs::OFlags::RDONLY)
}

#[cfg(target_os = "linux")]
pub(crate) fn open_regular_snapshot_read(expected: &Snapshot) -> Result<std::fs::File, FsError> {
    open_regular_snapshot_access(expected, &expected.path, || {}, rustix::fs::OFlags::RDONLY)
}

#[cfg(target_os = "linux")]
pub(crate) fn open_regular_snapshot_write(expected: &Snapshot) -> Result<std::fs::File, FsError> {
    open_regular_snapshot_access(expected, &expected.path, || {}, rustix::fs::OFlags::WRONLY)
}

/// Перевод errno rustix в `FsError` с путём: одно место вместо замыкания
/// в каждом open-by-snapshot (link/attributes/ops/dupes_verify).
#[cfg(target_os = "linux")]
pub(crate) fn errno_error(error: rustix::io::Errno, path: &Path) -> FsError {
    FsError::from_io(
        &std::io::Error::from_raw_os_error(error.raw_os_error()),
        path,
    )
}

#[cfg(target_os = "linux")]
fn open_regular_snapshot_access(
    expected: &Snapshot,
    display: &Path,
    before_open: impl FnOnce(),
    access: rustix::fs::OFlags,
) -> Result<std::fs::File, FsError> {
    use rustix::fs::{self, Mode, OFlags};
    use std::os::fd::AsRawFd;
    let path = display;
    let resolved = &expected.path;
    before_open();
    let err = |error: rustix::io::Errno| errno_error(error, path);
    let handle = std::fs::File::from(
        fs::open(
            resolved,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(err)?,
    );
    let check = |file: &std::fs::File| -> Result<(), FsError> {
        let meta = file
            .metadata()
            .map_err(|error| FsError::from_io(&error, path))?;
        if !meta.file_type().is_file()
            || !expected.same_element(&snapshot_from_metadata(resolved, &meta))
        {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            });
        }
        Ok(())
    };
    check(&handle)?;
    let dir = fs::open(
        "/proc/self/fd",
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    const PROC_SUPER_MAGIC: u64 = 0x9fa0;
    if fs::fstatfs(&dir).map_err(err)?.f_type as u64 != PROC_SUPER_MAGIC {
        return Err(FsError::Unsupported {
            what: "нет проверенного procfs для безопасного чтения источника",
        });
    }
    let fd = fs::openat(
        &dir,
        handle.as_raw_fd().to_string().as_str(),
        access | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    let file = std::fs::File::from(fd);
    check(&file)?;
    Ok(file)
}

/// Открыть существующую обычную запись, не следуя заключительной ссылке и не открывая
/// устройство или FIFO. Только Linux: для чтения нужна проверенная `/proc/self/fd`.
/// Родительские компоненты пути не закреплены; доверенный каталог всё ещё необходим.
#[cfg(target_os = "linux")]
pub fn open_regular_nofollow_read(path: &Path) -> std::io::Result<std::fs::File> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::other("ожидался обычный файл без ссылки"));
    }
    let expected = snapshot_from_metadata(path, &metadata);
    open_regular_snapshot_read(&expected).map_err(|error| std::io::Error::other(error.to_string()))
}

/// Прочитать ограниченный текстовый вход. На Linux открытие закреплено за обычным файлом без
/// следования заключительной ссылке; на остальных платформах тип проверяется до открытия.
/// Чтение получает не более `limit + 1` байт и после него сверяет размер/снимок: превышение или
/// изменение — полный отказ, частичный документ наружу не возвращается.
pub fn read_regular_text_bounded(path: &Path, limit: u64) -> Result<String, FsError> {
    use std::io::Read;

    let path_metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if !path_metadata.file_type().is_file() {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    #[cfg(target_os = "linux")]
    let file = open_regular_nofollow_read(path).map_err(|error| FsError::from_io(&error, path))?;
    #[cfg(not(target_os = "linux"))]
    let file = std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?;

    let before = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    let too_large = || FsError::Io {
        path: Some(path.to_path_buf()),
        message: format!("вход превышает предел чтения {limit} байт"),
    };
    if before.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    (&file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| FsError::from_io(&error, path))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(too_large());
    }
    let after = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    let before_snapshot = snapshot_from_metadata(path, &before);
    let after_snapshot = snapshot_from_metadata(path, &after);
    if before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || !before_snapshot.same_element(&after_snapshot)
        || !before_snapshot.still_same()
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    String::from_utf8(bytes).map_err(|error| {
        FsError::from_io(
            &std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            path,
        )
    })
}

/// Добавление к обычному файлу без перехода по заключительной ссылке на Linux.
/// Если `create`, новое имя создаётся исключительно (`0600` с учётом umask); существующее сначала
/// открывается как `O_PATH` и сверяется; файл с несколькими жёсткими ссылками отвергается.
/// Это не доказывает происхождение файла и не защищает подменяемые родительские каталоги,
/// запись в тот же inode или переименование после проверки. Каталог должен быть доверенным.
#[cfg(target_os = "linux")]
pub fn open_regular_nofollow_append(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    use rustix::fs::{self, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;

    let flags = OFlags::RDWR
        | OFlags::APPEND
        | OFlags::CLOEXEC
        | OFlags::NOFOLLOW
        | OFlags::NONBLOCK
        | OFlags::NOCTTY;
    let created = if create {
        match fs::open(
            path,
            flags | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(fd) => Some(std::fs::File::from(fd)),
            Err(rustix::io::Errno::EXIST) => None,
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    let file = match created {
        Some(file) => file,
        None => {
            let metadata = std::fs::symlink_metadata(path)?;
            if !metadata.file_type().is_file() || metadata.nlink() != 1 {
                return Err(std::io::Error::other(
                    "ожидался обычный файл без дополнительных ссылок",
                ));
            }
            let expected = snapshot_from_metadata(path, &metadata);
            open_regular_snapshot_access(&expected, path, || {}, OFlags::RDWR | OFlags::APPEND)
                .map_err(|error| std::io::Error::other(error.to_string()))?
        }
    };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file()
        || metadata.nlink() != 1
        || !snapshot_from_metadata(path, &metadata).still_same()
    {
        return Err(std::io::Error::other(
            "имя или тип файла изменились при открытии",
        ));
    }
    Ok(file)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn open_regular_for_copy(path: &Path) -> Result<std::fs::File, FsError> {
    // На этих ОС между проверкой типа и открытием остаётся гонка.
    regular_file(path)?;
    std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))
}

/// Копирует элементы в каталог `destination`.
pub fn copy(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    run_copy(
        sources,
        destination,
        policy,
        control,
        false,
        None,
        VerifyMode::Off,
    )
}

/// Копия с проверкой после записи: `verify` — `Off` (как `copy`), размер, CRC-32 или
/// SHA-256. Проверка идёт между записью и публикацией: не сошлось — имя назначения не занято.
pub fn copy_with(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    run_copy(sources, destination, policy, control, false, None, verify)
}

/// Копия с ожиданием: `seen` — снимок назначения из диалога конфликта. При `Overwrite` элемент,
/// по которому человек отвечал, сверяется с этим снимком **перед** копией; расхождение — отказ
/// Без снимка — тот же `copy`.
pub fn copy_seen(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    seen: Option<&Snapshot>,
) -> Result<OpReport, FsError> {
    run_copy(
        sources,
        destination,
        policy,
        control,
        false,
        seen,
        VerifyMode::Off,
    )
}

/// Копия или перенос путей с проверкой после записи: режим задаёт `moving`.
pub fn transfer_seen_with(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    run_copy(sources, destination, policy, control, moving, seen, verify)
}

/// Одна пара копирования по сравнению источника с назначением: явное
/// назначение вместо «источники + каталог», поэтому вложенные файлы не уплощаются
/// в корень назначения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyPair {
    pub source: PathBuf,
    pub target: PathBuf,
    /// Состояние назначения в момент сравнения. `None` — назначения тогда не было:
    /// появившееся с тех пор имя — отказ, а не перезапись.
    pub expected: Option<PairExpect>,
}

/// Что лежало в назначении, когда сравнение составляло список.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairExpect {
    /// Размер файла; `None` — сравнивалась ссылка, а не обычный файл.
    pub size: Option<u64>,
    /// Время изменения назначения, если файловая система его отдала.
    pub modified_ms: Option<u64>,
    /// Без идентификатора записи перезапись запрещена.
    pub id: Option<FileId>,
}

/// Копирование выбранных по сравнению пар. Отметка в списке сравнения — согласие
/// на перезапись именно отмеченных изменённых файлов, поэтому политики конфликта
/// здесь нет: изменённые пары перезаписываются, новые создаются без затирания.
/// Назначение сверяется до записи и перед публикацией. Сверка не атомарна с заменой;
/// ограничения названы в `FS-SAFETY.md`. Защита занятых файлов — как у обычной копии.
pub fn copy_pairs(
    pairs: &[CopyPair],
    control: &dyn Control,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    let sources: Vec<PathBuf> = pairs.iter().map(|pair| pair.source.clone()).collect();
    refuse_busy(&sources)?;
    let mut report = OpReport::default();
    for pair in pairs {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        match copy_pair(pair, control, verify, &mut report) {
            Ok(()) => {}
            // Сделанное и оставленное называются вместе с ошибкой — тот же
            // контракт, что у `run_copy`: голый `Err` терял бы журнал отмены.
            Err(error) if report.has_effects() => {
                report.error = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(error),
        }
        if report.canceled {
            return Ok(report);
        }
    }
    Ok(report)
}

fn copy_pair(
    pair: &CopyPair,
    control: &dyn Control,
    verify: VerifyMode,
    report: &mut OpReport,
) -> Result<(), FsError> {
    let seen = match &pair.expected {
        None => {
            match std::fs::symlink_metadata(&pair.target) {
                Ok(_) => {
                    return Err(FsError::Io {
                        path: Some(pair.target.clone()),
                        message: "назначение появилось после сравнения; ничего не заменено"
                            .to_string(),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(FsError::from_io(&error, &pair.target)),
            }
            None
        }
        Some(expected) => {
            let meta = std::fs::symlink_metadata(&pair.target)
                .map_err(|error| FsError::from_io(&error, &pair.target))?;
            let actual_ms = meta
                .modified()
                .ok()
                .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let same_time = expected
                .modified_ms
                .is_none_or(|want| actual_ms == Some(want));
            let same_size = match expected.size {
                Some(size) => meta.is_file() && meta.len() == size,
                None => meta.file_type().is_symlink(),
            };
            let current = snapshot_from_metadata(&pair.target, &meta);
            let same_id = expected
                .id
                .as_ref()
                .is_some_and(|want| want.identifies_entry() && current.id == *want);
            if !same_size || !same_time || !same_id || !current.still_same() {
                return Err(FsError::Io {
                    path: Some(pair.target.clone()),
                    message:
                        "назначение изменилось или его личность неизвестна; ничего не заменено"
                            .to_string(),
                });
            }
            Some(current)
        }
    };
    if let Some(parent) = pair.target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
    }
    let facts = RootFacts {
        seen: seen.as_ref(),
        ours_root: false,
    };
    if !copy_tree(
        &pair.source,
        &pair.target,
        control,
        report,
        seen.is_some(),
        Some(&facts),
        verify,
        0,
    )? {
        report.canceled = true;
    }
    Ok(())
}

/// Перенос: `rename`, а при копировании — частичный результат с сохранением источника.
pub fn move_entries(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    run_copy(
        sources,
        destination,
        policy,
        control,
        true,
        None,
        VerifyMode::Off,
    )
}

/// Перенос с проверкой после записи: если понадобилась копия, источник остаётся, а отчёт частичный.
pub fn move_with(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    run_copy(sources, destination, policy, control, true, None, verify)
}

/// Перенос подтверждённых элементов: снимки сняты там, где человек выбирал (`tn_fs::confirm`),
/// а не в момент выполнения. Расхождение — отказ `element-changed`, ничего не перенесено
/// (очередь хранила пути, а не элементы).
pub fn move_confirmed(
    confirmed: &[Confirmed],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    run_copy_confirmed(
        confirmed,
        destination,
        policy,
        control,
        true,
        None,
        VerifyMode::Off,
    )
}

/// Копия или перенос подтверждённых снимков с проверкой после записи: режим задаёт `moving`.
pub fn transfer_confirmed_with(
    confirmed: &[Confirmed],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    run_copy_confirmed(confirmed, destination, policy, control, moving, seen, verify)
}

/// Копия подтверждённых элементов: тот же договор, что у `move_confirmed`.
pub fn copy_confirmed(
    confirmed: &[Confirmed],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    seen: Option<&Snapshot>,
) -> Result<OpReport, FsError> {
    run_copy_confirmed(
        confirmed,
        destination,
        policy,
        control,
        false,
        seen,
        VerifyMode::Off,
    )
}

fn run_copy_confirmed(
    confirmed: &[Confirmed],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    let meta =
        std::fs::metadata(destination).map_err(|error| FsError::from_io(&error, destination))?;
    if !meta.is_dir() {
        return Err(FsError::NotADirectory {
            path: destination.to_path_buf(),
        });
    }
    // Подтверждение выбора не отменяет платформенную проверку занятости: файл могли
    // открыть после вопроса, а Windows-ветка обязана отказаться до первого эффекта.
    let sources: Vec<PathBuf> = confirmed.iter().map(|given| given.path.clone()).collect();
    refuse_busy(&sources)?;
    let mut report = OpReport::default();
    for given in confirmed {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        let part = match one_entry_hooked(
            &given.path,
            destination,
            policy,
            control,
            moving,
            seen,
            &mut report,
            Some(given),
            &|| {},
            &|| {},
            verify,
        ) {
            Ok(part) => part,
            Err(error) if report.has_effects() => {
                report.error = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        report.merge(part);
        if report.pending.is_some() || report.error.is_some() || report.canceled {
            return Ok(report);
        }
    }
    Ok(report)
}

/// Перенос с ожиданием: то же, что `copy_seen`, для `move_entries`.
pub fn move_seen(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    seen: Option<&Snapshot>,
) -> Result<OpReport, FsError> {
    run_copy(
        sources,
        destination,
        policy,
        control,
        true,
        seen,
        VerifyMode::Off,
    )
}

fn run_copy(
    sources: &[PathBuf],
    destination: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    // Назначение остаётся тем, что назвал человек: отчёт и диалог конфликта
    // показывают его путь. Канонический путь (на Windows с `\\?\`) нужен только
    // для проверки «внутрь себя» и не должен утекать в `state`.
    let meta =
        std::fs::metadata(destination).map_err(|error| FsError::from_io(&error, destination))?;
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
        let part = match one_entry(
            source,
            destination,
            policy,
            control,
            moving,
            seen,
            &mut report,
            verify,
        ) {
            Ok(part) => part,
            // Сделанное и оставленное называются вместе с ошибкой: голый `Err` терял бы и
            // отчёт, и журнал отмены (`FS-SAFETY.md` §1.5).
            Err(error) if report.has_effects() => {
                report.error = Some(error);
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        report.merge(part);
        if report.pending.is_some() || report.error.is_some() || report.canceled {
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

#[allow(clippy::too_many_arguments)]
fn one_entry(
    source: &Path,
    destination_dir: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    report: &mut OpReport,
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    one_entry_hooked(
        source,
        destination_dir,
        policy,
        control,
        moving,
        seen,
        report,
        None,
        &|| {},
        &|| {},
        verify,
    )
}

/// Тестовые окна: после первичного выбора имени и перед эксклюзивным созданием корня.
/// На обоих этапах по пути может появиться чужая запись.
#[allow(clippy::too_many_arguments)]
fn one_entry_hooked(
    source: &Path,
    destination_dir: &Path,
    policy: ConflictPolicy,
    control: &dyn Control,
    moving: bool,
    seen: Option<&Snapshot>,
    report: &mut OpReport,
    confirmed: Option<&Confirmed>,
    after_selection: &dyn Fn(),
    during: &dyn Fn(),
    verify: VerifyMode,
) -> Result<OpReport, FsError> {
    // 1. Снимок источника.
    let shot = snapshot(source)?;
    // Источник сверяется с тем, что человек выбирал, а не с тем, что лежит по пути сейчас:
    // между выбором и выполнением задача ждёт в очереди и висит на конфликте, и по тому же пути
    // может оказаться уже другой файл — перенос унёс бы его.
    if let Some(confirmed) = confirmed {
        if confirmed.path != *source || !confirmed.shot.same_element(&shot) {
            return Err(FsError::ElementChanged {
                path: source.to_path_buf(),
            });
        }
        if let Some(before) = &confirmed.tree
            && tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT)? != *before
        {
            return Err(FsError::ElementChanged {
                path: source.to_path_buf(),
            });
        }
    }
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

    // Ответ «заменить» относится к увиденной записи. Если она уже исчезла,
    // продолжаем как при свободном имени, но без права замены: новая запись,
    // появившаяся позже, должна вызвать вопрос или отказ, а не быть затёртой.
    // Другие ошибки чтения метаданных не означают, что имя свободно.
    let (policy, seen) = match (policy, seen) {
        (ConflictPolicy::Overwrite, Some(previous)) if previous.path == candidate => {
            match snapshot(&candidate) {
                Err(FsError::NotFound { .. }) => (ConflictPolicy::Ask, None),
                Err(error) => return Err(error),
                Ok(_) => (policy, seen),
            }
        }
        _ => (policy, seen),
    };

    let mut selected_free = false;
    let target = if same_entry(&shot, &candidate) {
        // Копирование элемента в его же каталог: ничего не делаем.
        out.skipped.push(source.to_path_buf());
        return Ok(out);
    } else if let Ok(dest_meta) = std::fs::symlink_metadata(&candidate) {
        let both_dirs = shot.is_dir && dest_meta.is_dir();
        // Файл против каталога по одному имени: замена необратима, а «объединить» и «оставить оба»
        // тут ничего не значат. Это отказ, а не диалог — подтверждать человеку нечего
        // (`FS-SAFETY.md` §4).
        let source_is_dir = shot.is_dir && !shot.is_symlink;
        let dest_is_dir = dest_meta.is_dir() && !dest_meta.file_type().is_symlink();
        if !matches!(policy, ConflictPolicy::Skip | ConflictPolicy::KeepBoth)
            && source_is_dir != dest_is_dir
        {
            return Err(FsError::Io {
                path: Some(candidate),
                message:
                    "файл и каталог с одним именем: замена не выполняется, сначала уберите одно"
                        .to_string(),
            });
        }
        match policy {
            ConflictPolicy::Ask => {
                out.pending = Some(pending_conflict(source, &shot, &candidate)?);
                return Ok(out);
            }
            ConflictPolicy::Skip => {
                out.skipped.push(source.to_path_buf());
                return Ok(out);
            }
            ConflictPolicy::KeepBoth => {
                selected_free = true;
                unique_path(destination_dir, &name)?
            }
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
        selected_free = true;
        candidate
    };
    after_selection();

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

    // Если увиденное назначение осталось по пути, сверяем его перед быстрым переносом.
    // Исчезнувшее до старта переведено выше в режим без перезаписи.
    ensure_seen_target_current(&target, seen, policy == ConflictPolicy::Overwrite)?;

    // 3–5. Перенос внутри тома — это rename, копия только на EXDEV.
    if moving && !target.exists() {
        let tree = confirmed.and_then(|given| given.tree.as_deref());
        match checked_move_with(source, &target, &shot, tree, control, || {
            rename_without_overwrite(source, &target, shot.is_dir)
        })? {
            CheckedMove::Uncertain(reason) => {
                OpReport::name_once(&mut out.possibly_changed, source);
                OpReport::name_once(&mut out.possibly_changed, &target);
                out.error = Some(uncertain_rename_error(source, &target, reason.as_ref()));
                return Ok(out);
            }
            CheckedMove::Renamed => {
                if shot.is_dir {
                    out.dirs += 1;
                } else {
                    control.start_file(source, shot.size);
                    out.files += 1;
                    out.bytes += shot.size;
                    control.add_bytes(shot.size);
                    control.add_file();
                }
                out.moved.push((source.to_path_buf(), target));
                return Ok(out);
            }
            // Имя заняли, пока мы сверяли: перезапись по умолчанию запрещена
            // (I17), поэтому решает не наша скорость, а выбор человека.
            CheckedMove::Occupied => match policy {
                ConflictPolicy::Ask => {
                    out.pending = Some(pending_conflict(source, &shot, &target)?);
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
            // Другой том или нет атомарного переноса без замены: копируем.
            CheckedMove::NeedsCopy => {}
        }
    }

    let target_metadata = match std::fs::symlink_metadata(&target) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(FsError::from_io(&error, &target)),
    };
    let existed = target_metadata.is_some() && !same_entry(&shot, &target);
    if selected_free && existed {
        // Имя заняли после первичного выбора. Нельзя трактовать новый каталог как тот,
        // на объединение с которым уже ответили: по Ask снова спрашиваем, Skip пропускает,
        // KeepBoth отказывает вместо молчаливого слияния.
        match policy {
            ConflictPolicy::Ask => {
                out.pending = Some(pending_conflict(source, &shot, &target)?);
                return Ok(out);
            }
            ConflictPolicy::Skip => {
                out.skipped.push(source.to_path_buf());
                return Ok(out);
            }
            ConflictPolicy::KeepBoth => return Err(FsError::AlreadyExists { path: target }),
            ConflictPolicy::Overwrite | ConflictPolicy::Merge => {}
        }
    }
    let overwriting = existed;
    if policy == ConflictPolicy::Merge && shot.is_dir && existed {
        ensure_disjoint_merge(source, &target)?;
    }
    // Ответ «заменить» относится к тому элементу, который человек видел в диалоге. Если по пути
    // уже другое — не заменяем: иначе подмена между ответом и публикацией уносила бы чужой файл
    // в резерв и удаляла его.
    ensure_seen_target_current(&target, seen, policy == ConflictPolicy::Overwrite)?;
    let allow_overwrite = policy == ConflictPolicy::Overwrite;
    // Корень считается **нашим** только тогда, когда его создал наш `create_dir`, а не «имени не
    // было, когда мы смотрели»: между сверкой и созданием каталог мог появиться, и внутри уже
    // чужое. Создаём корень здесь, чтобы ответ был фактом, и записываем его в отчёт
    // сразу — прерванное копирование оставляет в назначении дерево, о котором отчёт обязан знать.
    // Перенос между томами идёт копией: новое дерево в назначении — тоже наше, и его надо
    // назвать, иначе прерванный перенос оставляет в назначении ничей кусок.
    // Дерево источника — **до** создания корня в назначении: если снимок не прочитался, ошибка
    // не должна оставить в назначении пустой каталог, о котором отчёт не знает.
    let source_tree = if moving && shot.is_dir && !shot.is_symlink {
        Some(tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT)?)
    } else {
        None
    };
    let mut created_root = false;
    let mut foreign_root = false;
    if !existed && shot.is_dir {
        during();
        match claim_root(&target)? {
            RootClaim::Ours => {
                created_root = true;
                out.created.push(target.clone());
                note_created_directory(&mut out, &target);
            }
            RootClaim::Foreign => {
                foreign_root = true;
                // Каталог появился, пока мы сверяли. Прежде внутрь писали без вопроса — то есть
                // клали наше дерево в чужое, о котором человек не знал, а через ссылку могли попасть
                // и вовсе в другое место.
                //
                // Ссылка — отказ всегда: путь копирования прошёл бы через неё.
                if std::fs::symlink_metadata(&target)
                    .is_ok_and(|meta| meta.file_type().is_symlink())
                {
                    return Err(FsError::Io {
                        path: Some(target.clone()),
                        message: "по имени назначения появилась символическая ссылка: копирование \
                                  через неё не выполняется"
                            .to_string(),
                    });
                }
                match policy {
                    // «Спросить» — спрашиваем: ответ относится к тому каталогу, которого человек
                    // не видел, и решать ему.
                    ConflictPolicy::Ask => {
                        out.pending = Some(pending_conflict(source, &shot, &target)?);
                        return Ok(out);
                    }
                    ConflictPolicy::Skip => {
                        out.skipped.push(source.to_path_buf());
                        return Ok(out);
                    }
                    // «Оставить оба» не разрешает слияние с внезапно занятым новым именем.
                    ConflictPolicy::KeepBoth => {
                        return Err(FsError::AlreadyExists { path: target });
                    }
                    // «Заменить» и «объединить» разрешают запись в существующий каталог.
                    ConflictPolicy::Overwrite | ConflictPolicy::Merge => {}
                }
            }
        }
    }
    let facts = RootFacts {
        seen: seen.filter(|_| policy == ConflictPolicy::Overwrite),
        ours_root: created_root,
    };
    let delayed = MoveFileControl(control);
    // Для обычного файла на новом имени прогресс завершения относится к переносу,
    // а не только к публикации копии. При замене и для ссылок сохраняем прежний
    // момент события копирования.
    let delay_completion = moving && !shot.is_dir && !shot.is_symlink && !existed;
    let copy_control: &dyn Control = if delay_completion { &delayed } else { control };
    let copied = match copy_tree(
        source,
        &target,
        copy_control,
        &mut out,
        allow_overwrite,
        Some(&facts),
        verify,
        0,
    ) {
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
        // 6. Проверка источника и копии: тот ли элемент, что читали.
        // Отказы сверки уходят в отчёт, а не мимо него: уже сделанная копия должна попасть
        // в журнал отмены (`FS-SAFETY.md` §1.5).
        // Отказ сверки не прячет готовую копию: она на диске, и отчёт обязан её назвать
        // — иначе дерево в назначении выглядит ничьим.
        let stop = |out: &mut OpReport, error: FsError| {
            out.error = Some(error);
            // Копия уже опубликована: не называем заменённый чужой файл новым созданием.
            if shot.is_dir && (overwriting || foreign_root) {
                OpReport::name_once(&mut out.merged, &target);
            } else if overwriting {
                OpReport::name_once(&mut out.overwritten, &target);
            } else {
                OpReport::name_once(&mut out.created, &target);
            }
        };
        if !shot.still_same() {
            stop(
                &mut out,
                FsError::Io {
                    path: Some(source.to_path_buf()),
                    message: "источник изменился во время переноса; не удалён".to_string(),
                },
            );
            return Ok(out);
        }
        // Содержимое источника: свежие правки детей корневой снимок не видит.
        if let Some(before) = &source_tree {
            let now = match tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT) {
                Ok(now) => now,
                Err(error) => {
                    stop(&mut out, error);
                    return Ok(out);
                }
            };
            if &now != before {
                stop(
                    &mut out,
                    FsError::Io {
                        path: Some(source.to_path_buf()),
                        message: "содержимое источника изменилось во время переноса; не удалён"
                            .to_string(),
                    },
                );
                return Ok(out);
            }
        }
        // Сравниваем все записи копии, а не только существование корня каталога:
        // иначе пропавший или изменённый ребёнок означал бы потерю единственной версии файла.
        if let Err(error) =
            verify_move_copy(source, &target, &shot, source_tree.as_deref(), control)
        {
            let canceled = matches!(&error, FsError::Canceled);
            stop(&mut out, error);
            if canceled {
                out.canceled = true;
                out.error = None;
            }
            return Ok(out);
        }
        // Пока читались копии, дерево тоже могло измениться. Проверка не атомарна с путями;
        // независимо от её результата источник не снимается автоматически.
        if let Some(before) = &source_tree {
            match tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT) {
                Ok(now) if &now == before => {}
                Ok(_) => {
                    stop(
                        &mut out,
                        FsError::ElementChanged {
                            path: source.to_path_buf(),
                        },
                    );
                    return Ok(out);
                }
                Err(error) => {
                    stop(&mut out, error);
                    return Ok(out);
                }
            }
        } else if !shot.still_same() {
            stop(
                &mut out,
                FsError::ElementChanged {
                    path: source.to_path_buf(),
                },
            );
            return Ok(out);
        }
        // Проверка и unlink/rmdir не могут быть атомарными: за это время источник или копию
        // могут заменить. Нельзя завершать перенос за счёт удаления единственной версии.
        // Копия уже опубликована; честный частичный итог оставляет оба имени для человека.
        stop(
            &mut out,
            FsError::Io {
                path: Some(source.to_path_buf()),
                message: format!(
                    "копия создана: {}; источник не удалён намеренно: безопасное удаление после копирования не гарантируется; проверьте копию и при необходимости удалите источник вручную",
                    target.display()
                ),
            },
        );
        return Ok(out);
    }
    if overwriting {
        if shot.is_dir {
            // Каталог уже был: внутри теперь и старые файлы, и наши — отменить
            // это, не тронув чужого, нельзя, и мы это честно помечаем.
            out.merged.push(target);
        } else {
            OpReport::name_once(&mut out.overwritten, &target);
        }
    } else if existed || foreign_root {
        // Папка была (или появилась, пока мы сверяли): внутри есть и чужое — это «объединено».
        OpReport::name_once(&mut out.merged, &target);
    } else if !created_root {
        // Каталог уже назван выше — второй раз его в отчёт не кладём.
        OpReport::name_once(&mut out.created, &target);
    }
    Ok(out)
}

/// Чей корень копии: ответ даёт сам `create_dir`, а не прежняя сверка «имени не было».
///
/// Между проверкой и созданием каталог мог появиться, и внутри уже чужое — назвать такой корень
/// своим значило бы обещать, что внутри только наше.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootClaim {
    /// Создали мы — дерево целиком наше.
    Ours,
    /// Имя заняли между сверкой и созданием — внутрь пишем, но корень не наш.
    Foreign,
}

// Новый каталог с закрытыми правами: выставлять права позже по имени небезопасно,
// а выставлять их раньше может открыть содержимое или запретить создание детей.
fn create_private_directory(path: &Path) -> std::io::Result<()> {
    // На Unix права задаются до создания; на Windows режима нет, и `mut` там не нужен.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn note_created_directory(report: &mut OpReport, path: &Path) {
    report.notes.push(format!(
        "проверьте права нового каталога {}: права источника автоматически не перенесены",
        path.display()
    ));
}

fn claim_root(target: &Path) -> Result<RootClaim, FsError> {
    match create_private_directory(target) {
        Ok(()) => Ok(RootClaim::Ours),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(RootClaim::Foreign),
        Err(error) => Err(FsError::from_io(&error, target)),
    }
}

/// Ответ «заменить» относится к тому элементу, который человек видел в диалоге: если по пути
/// назначения уже другой элемент — ничего не заменяем (иначе подмена между ответом и публикацией
/// уносила бы чужой файл в резерв и удаляла его). Общий гард перемещения и копирования.
fn ensure_seen_target_current(
    target: &Path,
    seen: Option<&Snapshot>,
    allowed: bool,
) -> Result<(), FsError> {
    if allowed
        && let Some(seen) = seen
        && seen.path == target
        && !seen.still_same()
    {
        return Err(FsError::Io {
            path: Some(target.to_path_buf()),
            message: "назначение изменилось после подтверждения; ничего не заменено".to_string(),
        });
    }
    Ok(())
}

/// «Объединить» — только для **непересекающихся** деревьев (`FS-SAFETY.md` §4): совпавшее имя
/// внутри — отказ `already-exists` с путём, а не диалог. Обещание «встаёт на паузу и спрашивает»
/// Относится к конфликту верхнего уровня; здесь зафиксированный контракт от — отказ, а не вести
/// диалог из глубины дерева.
fn ensure_disjoint_merge(source: &Path, target: &Path) -> Result<(), FsError> {
    let entries = std::fs::read_dir(source).map_err(|e| FsError::from_io(&e, source))?;
    for entry in entries {
        let entry = entry.map_err(|e| FsError::from_io(&e, source))?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        match std::fs::symlink_metadata(&to) {
            Ok(dest) => {
                let src =
                    std::fs::symlink_metadata(&from).map_err(|e| FsError::from_io(&e, &from))?;
                if src.is_dir() && dest.is_dir() {
                    ensure_disjoint_merge(&from, &to)?;
                } else {
                    return Err(FsError::AlreadyExists { path: to });
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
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

/// Повторно сверить каждую запись копии; источник после этого автоматически не снимается. Лишние файлы в объединённом
/// каталоге допустимы; ссылки сравниваются как ссылки, без чтения их целей.
fn verify_move_copy(
    source: &Path,
    target: &Path,
    root: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
) -> Result<(), FsError> {
    let entries = tree.unwrap_or_else(|| std::slice::from_ref(root));
    for original in entries {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        if !original.still_same() {
            return Err(FsError::ElementChanged {
                path: original.path.clone(),
            });
        }
        let relative = original
            .path
            .strip_prefix(source)
            .map_err(|_| FsError::Io {
                path: Some(original.path.clone()),
                message: "элемент снимка вне исходного дерева; источник не удалён".to_string(),
            })?;
        let copy = if relative.as_os_str().is_empty() {
            target.to_path_buf()
        } else {
            target.join(relative)
        };
        let metadata =
            std::fs::symlink_metadata(&copy).map_err(|error| FsError::from_io(&error, &copy))?;
        let copy_type = metadata.file_type();
        let mismatch = || FsError::Io {
            path: Some(copy.clone()),
            message: "копия не совпала с источником; источник не удалён".to_string(),
        };
        if original.is_symlink {
            if !copy_type.is_symlink()
                || std::fs::read_link(&original.path)
                    .map_err(|error| FsError::from_io(&error, &original.path))?
                    != std::fs::read_link(&copy).map_err(|error| FsError::from_io(&error, &copy))?
            {
                return Err(mismatch());
            }
        } else if original.is_dir {
            if !copy_type.is_dir() {
                return Err(mismatch());
            }
        } else {
            if !copy_type.is_file() || !same_size(original, &copy) {
                return Err(mismatch());
            }
            // До сравнения отказываем специальным файлам и ссылкам. На Linux открываем
            // именно снимки через O_PATH; на других ОС между проверкой и open остаётся гонка.
            let source_meta = std::fs::symlink_metadata(&original.path)
                .map_err(|error| FsError::from_io(&error, &original.path))?;
            if !source_meta.file_type().is_file() {
                return Err(FsError::ElementChanged {
                    path: original.path.clone(),
                });
            }
            let copy_shot = snapshot_from_metadata(&copy, &metadata);
            #[cfg(target_os = "linux")]
            let equal = {
                let input = open_regular_snapshot_with(original, &original.path, || {})?;
                let output = open_regular_snapshot_with(&copy_shot, &copy, || {})?;
                equal_open_files(input, output, &original.path, &copy, control)?
            };
            #[cfg(not(target_os = "linux"))]
            let equal = equal_file_bytes(&original.path, &copy, control)?;
            if !equal || !copy_shot.still_same() {
                return Err(mismatch());
            }
        }
        if !original.still_same() {
            return Err(FsError::ElementChanged {
                path: original.path.clone(),
            });
        }
    }
    Ok(())
}

pub(crate) fn equal_file_bytes(
    source: &Path,
    target: &Path,
    control: &dyn Control,
) -> Result<bool, FsError> {
    #[cfg(target_os = "linux")]
    let open = |path: &Path| -> Result<std::fs::File, FsError> {
        let meta =
            std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
        if !meta.file_type().is_file() {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            });
        }
        open_regular_snapshot_with(&snapshot_from_metadata(path, &meta), path, || {})
    };
    #[cfg(not(target_os = "linux"))]
    let open =
        |path: &Path| std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path));
    equal_open_files(open(source)?, open(target)?, source, target, control)
}

fn equal_open_files(
    mut input: std::fs::File,
    mut copy: std::fs::File,
    source: &Path,
    target: &Path,
    control: &dyn Control,
) -> Result<bool, FsError> {
    let mut left = vec![0u8; 256 * 1024];
    let mut right = vec![0u8; left.len()];
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let size = input
            .read(&mut left)
            .map_err(|error| FsError::from_io(&error, source))?;
        if size == 0 {
            return copy
                .read(&mut right[..1])
                .map(|read| read == 0)
                .map_err(|error| FsError::from_io(&error, target));
        }
        match copy.read_exact(&mut right[..size]) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(FsError::from_io(&error, target)),
        }
        if left[..size] != right[..size] {
            return Ok(false);
        }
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
    /// Быстрый атомарный путь недоступен или другой том — требуется копирование.
    NeedsCopy,
}

/// Атомарное занятие свободного имени, если платформа и ФС поддерживают его.
/// `None` означает отсутствие операции, а не разрешение на обычный `rename`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn atomic_rename_no_replace(
    source: &Path,
    target: &Path,
) -> Option<std::io::Result<()>> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE) {
        Ok(()) => Some(Ok(())),
        Err(Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) => None,
        Err(error) => Some(Err(error.into())),
    }
}

/// Windows: `MoveFileExW` **без** `REPLACE_EXISTING` и **без** `COPY_ALLOWED`.
///
/// Занятое имя даёт `ERROR_ALREADY_EXISTS` → `AlreadyExists`, другой том — `ERROR_NOT_SAME_DEVICE`
/// → `CrossesDevices` (то есть «нужна копия», как и на Unix). Копию флагом `COPY_ALLOWED` не
/// просим: `MoveFileExW` с ним может вернуть успех, оставив источник, — это не перенос.
///
/// Что этот путь **не** обещает: сверки личности источника с самим вызовом (она остаётся до него,
/// как и на Unix), поведения на FAT/exFAT (жёстких ссылок и части флагов там нет) и на сетевых ФС,
/// и работы с точками повторной обработки. Проверено это только на настоящей Windows.
#[cfg(windows)]
pub(crate) fn atomic_rename_no_replace(
    source: &Path,
    target: &Path,
) -> Option<std::io::Result<()>> {
    Some(move_atomic_without_replace(source, target))
}

#[cfg(windows)]
fn move_atomic_without_replace(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    // `atomicwrites` добавляет завершающий NUL, но не отвергает внутренний: Windows прочитал бы
    // только начало имени, и перенос пошёл бы не по выбранному пути. Отвергаем до вызова.
    if source.as_os_str().encode_wide().any(|unit| unit == 0)
        || target.as_os_str().encode_wide().any(|unit| unit == 0)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "NUL в пути переименования",
        ));
    }
    atomicwrites::move_atomic(source, target)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn atomic_rename_no_replace(
    _source: &Path,
    _target: &Path,
) -> Option<std::io::Result<()>> {
    None
}

/// Перенос внутри тома: только атомарное имя без замены. Иначе требуется копирование;
/// пара hard link + unlink не атомарна и могла удалить подменённый источник.
fn rename_without_overwrite(
    source: &Path,
    target: &Path,
    is_dir: bool,
) -> Result<RenameAttempt, FsError> {
    rename_without_overwrite_with(
        source,
        target,
        is_dir,
        atomic_rename_no_replace(source, target),
    )
}

fn rename_without_overwrite_with(
    source: &Path,
    _target: &Path,
    _is_dir: bool,
    atomic: Option<std::io::Result<()>>,
) -> Result<RenameAttempt, FsError> {
    if let Some(result) = atomic {
        return match result {
            Ok(()) => Ok(RenameAttempt::Renamed),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Ok(RenameAttempt::Occupied)
            }
            Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
                Ok(RenameAttempt::NeedsCopy)
            }
            Err(error) => Err(FsError::from_io(&error, source)),
        };
    }
    // Успешный hard_link не доказывает, что под исходным именем к моменту unlink
    // всё ещё тот же объект. Не снимаем имя по догадке, даже если ссылки доступны.
    Ok(RenameAttempt::NeedsCopy)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CheckedMove {
    Renamed,
    Occupied,
    NeedsCopy,
    Uncertain(Option<FsError>),
}

/// Проверить до и после переноса; промежуток остаётся гонкой, поэтому не возвращаем
/// успешный перенос при неизвестном результате и не откатываем его по именам.
fn checked_move_with(
    source: &Path,
    target: &Path,
    shot: &Snapshot,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
    rename: impl FnOnce() -> Result<RenameAttempt, FsError>,
) -> Result<CheckedMove, FsError> {
    if !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: source.to_path_buf(),
        });
    }
    if let Some(expected) = tree
        && tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT)?.as_slice() != expected
    {
        return Err(FsError::ElementChanged {
            path: source.to_path_buf(),
        });
    }
    match rename() {
        Ok(RenameAttempt::Renamed) => {
            if moved_matches(shot, target, tree, control) {
                Ok(CheckedMove::Renamed)
            } else {
                Ok(CheckedMove::Uncertain(None))
            }
        }
        Ok(RenameAttempt::Occupied) => Ok(CheckedMove::Occupied),
        Ok(RenameAttempt::NeedsCopy) => Ok(CheckedMove::NeedsCopy),
        // На удалённой ФС ошибка после вызова не всегда доказывает отсутствие эффекта.
        Err(error) => Ok(CheckedMove::Uncertain(Some(error))),
    }
}

/// Проверка после уже выполненного переноса. Расхождение не разрешает автоматический
/// откат по имени: исходный путь или назначение могли занять другие записи.
fn moved_matches(
    shot: &Snapshot,
    target: &Path,
    tree: Option<&[Snapshot]>,
    control: &dyn Control,
) -> bool {
    let Ok(after) = snapshot(target) else {
        return false;
    };
    if !shot.same_element(&after) {
        return false;
    }
    let Some(tree) = tree else {
        return true;
    };
    let Ok(moved_tree) = tree_snapshot_with(target, control, TREE_SNAPSHOT_LIMIT) else {
        return false;
    };
    if tree.len() != moved_tree.len() {
        return false;
    }
    tree.iter().zip(&moved_tree).all(|(old, new)| {
        old.path
            .strip_prefix(&shot.path)
            .ok()
            .is_some_and(|relative| target.join(relative) == new.path && old.same_element(new))
    })
}

fn uncertain_rename_error(source: &Path, target: &Path, reason: Option<&FsError>) -> FsError {
    let detail = reason
        .map(|error| format!("; ошибка: {}", error.wire()))
        .unwrap_or_default();
    FsError::Io {
        path: Some(target.to_path_buf()),
        message: format!(
            "результат переименования неизвестен: операция могла выполниться или элемент мог измениться{detail}; проверьте источник {} и назначение {}; автоматического возврата нет",
            source.display(),
            target.display()
        ),
    }
}

/// Предел глубины рекурсивного обхода дерева (`copy_tree`, `measure_with`):
/// без него патологически глубокое дерево упиралось в стек процесса посреди
/// операции. За пределом — честный отказ/неполный счёт, а не падение.
const MAX_WALK_DEPTH: usize = 512;

/// Копирует дерево. Файлы публикуются через `.tn-part-*`; каталоги создаются сразу.
/// `false` — операцию отменили.
fn copy_tree(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
    // Подтверждённый человеком элемент и «корень создали мы»: то и другое относится только к
    // верхнему уровню, детям они не передаются.
    root: Option<&RootFacts>,
    verify: VerifyMode,
    depth: usize,
) -> Result<bool, FsError> {
    if depth > 0 {
        return copy_tree_inner(
            source,
            target,
            control,
            report,
            allow_overwrite,
            root,
            verify,
            depth,
        );
    }
    // Рекурсия по глубине до MAX_WALK_DEPTH в дебаге не влезает в обычный стек
    // потока (2 МиБ у воркера и тестовых потоков): кадр `copy_tree_inner`
    // крупный. Верхний уровень поэтому идёт в потоке со стеком с запасом —
    // предел глубины остаётся честным отказом, а не переполнением стека
    // вызывающего (как в `compare_dirs_with`).
    let result = std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || {
                copy_tree_inner(
                    source,
                    target,
                    control,
                    report,
                    allow_overwrite,
                    root,
                    verify,
                    depth,
                )
            });
        match spawned {
            Ok(handle) => match handle.join() {
                Ok(result) => result,
                Err(payload) => std::panic::resume_unwind(payload),
            },
            Err(error) => Err(FsError::Io {
                path: Some(source.to_path_buf()),
                message: format!("поток копирования дерева не запустился: {error}"),
            }),
        }
    });
    result
}

fn copy_tree_inner(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
    root: Option<&RootFacts>,
    verify: VerifyMode,
    depth: usize,
) -> Result<bool, FsError> {
    if depth > MAX_WALK_DEPTH {
        // Дальше — стек процесса. Ошибка называет причину, а не падение
        // потока вместе с операцией внутри.
        return Err(FsError::Io {
            path: Some(source.to_path_buf()),
            message: format!(
                "каталог глубже предела обхода {MAX_WALK_DEPTH} уровней: копия остановлена, дерево нужно разобрать вручную"
            ),
        });
    }
    if control.is_cancelled() {
        return Ok(false);
    }
    let shot = snapshot(source)?;

    if shot.is_symlink {
        // Внутрь ссылки не идём: копируем саму ссылку (`FS-SAFETY.md` §7). Прежде здесь стоял
        // `unreachable!`, а паника — потерянная операция (I26): инвариант может нарушить чужой диск
        // (ссылка, исчезнувшая между `snapshot` и разбором), и честный ответ лучше падения.
        //
        // Сбой чтения цели — явная ошибка, а не пустая цель: `unwrap_or_default()` делал из сбоя
        // ссылку «в никуда» и публиковал её.
        let link = std::fs::read_link(source).map_err(|error| FsError::from_io(&error, source))?;
        if !shot.still_same() {
            return Err(FsError::ElementChanged {
                path: source.to_path_buf(),
            });
        }
        let parent = target.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
        // Ссылка публикуется **как файл**: сначала она целиком появляется под временным именем, и
        // только потом занимает имя назначения. Прежний порядок снимал назначение до создания
        // ссылки, и отказ `symlink` (нет прав на ссылку, `EPERM`/`ENOSPC`) оставлял человека
        // без того файла, который он не удалял.
        let part = part_path(parent);
        symlink(&link, &part)?;
        let published = (|| {
            let written = snapshot(&part)?;
            if !written.is_symlink
                || std::fs::read_link(&part).ok().as_ref() != Some(&link)
                || !written.still_same()
                || !shot.still_same()
            {
                return Err(FsError::ElementChanged { path: part.clone() });
            }
            let seen = root
                .and_then(|facts| facts.seen)
                .filter(|seen| seen.path == target);
            let replacing = allow_overwrite && std::fs::symlink_metadata(target).is_ok();
            let result = if replacing {
                publish_guarded(&part, target, seen, Some(&written))
            } else if seen.is_some() {
                Err(FsError::ElementChanged {
                    path: target.to_path_buf(),
                })
            } else {
                publish_without_overwrite(&part, target).map(Publication::notes)
            };
            let notes = match result {
                Ok(notes) => notes,
                Err(error) => {
                    if replacing
                        || (seen.is_none() && !matches!(&error, FsError::AlreadyExists { .. }))
                    {
                        OpReport::name_once(&mut report.possibly_changed, target);
                    }
                    return Err(error);
                }
            };
            if let Err(error) = verify_published(&written, target, &notes) {
                OpReport::name_once(&mut report.possibly_changed, target);
                return Err(error);
            }
            Ok(notes)
        })();
        match published {
            Ok(notes) => report.notes.extend(notes),
            Err(error) => {
                // По пути временной ссылки уже может быть чужая запись: не удаляем её
                // только потому, что когда-то создали имя. Проверить остаток должен человек.
                OpReport::name_once(&mut report.parts_left, &part);
                return Err(error);
            }
        }
        report.files += 1;
        control.add_file();
        return Ok(true);
    }

    if shot.is_dir {
        match create_private_directory(target) {
            Ok(()) => note_created_directory(report, target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Каталог был не нашим: внутрь пишем поверх чужого, и это надо назвать сразу,
                // а не после успеха всего дерева. Корень, который **мы** только что
                // создали, — не «объединение с чужим»: он уже назван в `created`, и второй раз его
                // В отчёт не кладём.
                if !root.is_some_and(|facts| facts.ours_root) {
                    OpReport::name_once(&mut report.merged, target);
                }
            }
            Err(e) => return Err(FsError::from_io(&e, target)),
        };
        // Не считать ссылку или файл существующим каталогом, даже если create_dir сказал EEXIST.
        // Повторная проверка в конце лишь обнаруживает часть подмен, не защищая проход атомарно.
        let target_dir = snapshot(target)?;
        if !target_dir.is_dir || target_dir.is_symlink {
            return Err(FsError::ElementChanged {
                path: target.to_path_buf(),
            });
        }
        report.dirs += 1;
        let reader = std::fs::read_dir(source).map_err(|error| FsError::from_io(&error, source))?;
        for child in reader {
            let child = child.map_err(|error| FsError::from_io(&error, source))?;
            if !copy_tree_inner(
                &child.path(),
                &target.join(child.file_name()),
                control,
                report,
                allow_overwrite,
                None,
                verify,
                depth + 1,
            )? {
                return Ok(false);
            }
        }
        // Не менять права по имени: после создания его могли заменить чужой записью.
        // Потеря исходного каталога после копирования не должна выглядеть успехом.
        if !shot.still_same() {
            return Err(FsError::ElementChanged {
                path: source.to_path_buf(),
            });
        }
        let current = snapshot(target).map_err(|_| FsError::ElementChanged {
            path: target.to_path_buf(),
        })?;
        let same_id = match (&target_dir.id, &current.id) {
            (FileId::Fallback { .. }, FileId::Fallback { .. }) => true,
            (before, after) => before == after,
        };
        if !current.is_dir
            || current.is_symlink
            || !same_id
            || matches!((target_dir.created, current.created), (Some(a), Some(b)) if a != b)
        {
            return Err(FsError::ElementChanged {
                path: target.to_path_buf(),
            });
        }
        // Время каталога ставится после содержимого: создание детей внутри уже
        // сдвинуло бы его обратно. Идентичность проверена строкой выше.
        preserve_modified(shot.modified, target, report);
        return Ok(true);
    }

    control.start_file(source, shot.size);
    if !copy_file(
        source,
        target,
        control,
        report,
        allow_overwrite,
        root.and_then(|facts| facts.seen),
        verify,
    )? {
        return Ok(false);
    }
    report.files += 1;
    report.bytes += shot.size;
    control.add_file();
    Ok(true)
}

/// Что известно про верхний уровень копии: подтверждённый человеком элемент и чей это корень.
struct RootFacts<'a> {
    seen: Option<&'a Snapshot>,
    ours_root: bool,
}

/// Сохранить время изменения источника у только что опубликованной копии:
/// без этого быстрое сравнение «размер + время» после своей же копии видит всё
/// «изменённым по времени». Отказ установки — оговорка в отчёте, не откат копии:
/// данные уже на месте, и имя назначения честно названо.
fn preserve_modified(
    when: Option<std::time::SystemTime>,
    target: &Path,
    report: &mut OpReport,
) {
    let Some(when) = when else { return };
    let patch = crate::attributes::AttributePatch {
        times: Some(crate::attributes::TimePatch {
            modified: Some(when),
        }),
        ..Default::default()
    };
    if let Err(error) = crate::attributes::apply_patch(target, &patch) {
        report.notes.push(format!(
            "не удалось сохранить время изменения {}: {error}",
            target.display()
        ));
    }
}

/// Копия файла: `.tn-part-*` → `sync_all` → публикация через rename. Отмена посреди записи
/// оставляет временное имя на месте и **называет** его в отчёте (`parts_left`, `FS-SAFETY.md` §1.5).
fn copy_file(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
) -> Result<bool, FsError> {
    copy_file_with_publisher(
        source,
        target,
        control,
        report,
        allow_overwrite,
        seen,
        verify,
        publish_without_overwrite,
    )
}

#[allow(clippy::too_many_arguments)]
fn copy_file_with_publisher(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    allow_overwrite: bool,
    seen: Option<&Snapshot>,
    verify: VerifyMode,
    publish_new: impl FnOnce(&Path, &Path) -> Result<Publication, FsError>,
) -> Result<bool, FsError> {
    let parent = target.parent().ok_or_else(|| FsError::Io {
        path: Some(target.to_path_buf()),
        message: "у назначения нет каталога".to_string(),
    })?;
    std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;

    let replacing = allow_overwrite && std::fs::symlink_metadata(target).is_ok();
    // Снимок источника до чтения: проверка копии доказывает «на диск легло то, что прочитали», но
    // не «источник был одним и тем же файлом». Если он менялся под нами — это оговорка в отчёте,
    // А не отказ: держать файл открытым — обычное дело.
    let before = if verify.on() {
        Some(snapshot(source)?)
    } else {
        None
    };
    let (part, complete, written_shot) =
        write_part_checked(source, part_path(parent), control, report, verify)?;
    if let Some(before) = before
        && !snapshot(source).is_ok_and(|after| after.same_element(&before))
    {
        report.notes.push(format!(
            "копия могла быть снята с изменяемого файла: {}",
            source.display()
        ));
    }
    if !complete {
        // Недописанное имя оставляем на месте: удаление требует явного подтверждения.
        report.parts_left.push(part);
        return Ok(false);
    }
    // Сверка «тот ли элемент, который человек подтвердил» — **здесь**, а не только до копирования:
    // назначение могли заменить, пока шла запись временного имени, и `publish` унёс бы в резерв уже
    // другой файл. Окно сужается до одного вызова, но не исчезает: атомарного «замени, если тот же»
    // в `std` нет (`FS-SAFETY.md` §4).
    if let Some(seen) = seen
        && seen.path == target
        && !seen.still_same()
    {
        // Временное имя могло быть подменено. Не снимаем запись по одному имени;
        // путь называем независимо от того, удаётся ли сейчас прочитать метаданные.
        OpReport::name_once(&mut report.parts_left, &part);
        return Err(FsError::ElementChanged {
            path: target.to_path_buf(),
        });
    }
    // Часть могли подменить во время записи или проверки. Сверка не атомарна с rename,
    // но не разрешает публиковать уже обнаруженную подмену.
    if !written_shot.as_ref().is_some_and(|shot| shot.still_same()) {
        OpReport::name_once(&mut report.parts_left, &part);
        return Err(FsError::ElementChanged { path: part });
    }
    // 5. Публикация.
    let published = if allow_overwrite {
        publish_guarded(
            &part,
            target,
            seen.filter(|shot| shot.path == target),
            written_shot.as_ref(),
        )
    } else {
        publish_new(&part, target).map(Publication::notes)
    };
    match published {
        Ok(notes) => {
            if let Some(written) = &written_shot {
                if let Err(error) = verify_published(written, target, &notes) {
                    OpReport::name_once(&mut report.possibly_changed, target);
                    OpReport::name_once(&mut report.parts_left, &part);
                    return Err(error);
                }
            }
            report.notes.extend(notes);
        }
        Err(error) => {
            // При резервировании ошибка могла возникнуть после переноса старого назначения.
            // Отметка консервативна: некоторые отказы случаются и до изменения.
            if replacing || !matches!(&error, FsError::AlreadyExists { .. }) {
                OpReport::name_once(&mut report.possibly_changed, target);
            }
            // Кандидат на остаток называется даже при ошибке метаданных: имя могло исчезнуть
            // или быть подменено, и одно это имя не доказывает принадлежность операции.
            OpReport::name_once(&mut report.parts_left, &part);
            return Err(error);
        }
    }
    // «Перезаписано» называется **после** того, как это случилось: до публикации отчёт говорил о
    // замене, которой ещё не было, — при отмене или ошибке записи старый файл оставался целым, а
    // итог уже объявлял его потерянным (уточнено аудитом).
    if replacing {
        OpReport::name_once(&mut report.overwritten, target);
    }
    // Данные уже сброшены (`write_part`), но `rename` durable без сброса **каталога**
    // не становится: после сбоя питания копия могла бы не оказаться в списке (аудит 011, 3.6).
    sync_dir(parent);
    // Время источника — у копии. Тот ли это элемент, что опубликовали, сверяет
    // снимок назначения со снимком записанной части: подменённый по пути файл
    // чужое время не получит.
    let source_modified = std::fs::metadata(source)
        .ok()
        .and_then(|meta| meta.modified().ok());
    let still_written = written_shot
        .as_ref()
        .is_some_and(|written| snapshot(target).is_ok_and(|now| now.same_element(written)));
    if still_written {
        preserve_modified(source_modified, target, report);
    }
    Ok(true)
}

/// Копия одного файла под новым именем, без права перезаписи: «Сохранить как…» в просмотре.
/// Тот же путь, что у копирования панелей (`.tn-part-*`, `sync_all`, публикация без затирания,
/// сброс каталога), без отмены. Успех возвращает предупреждения о сохранённых именах.
pub fn copy_file_as(source: &Path, target: &Path) -> Result<Vec<String>, FsError> {
    copy_file_as_with(source, target, &CancelToken::new())
}

fn copy_file_as_with(
    source: &Path,
    target: &Path,
    control: &dyn Control,
) -> Result<Vec<String>, FsError> {
    copy_file_as_using(source, target, control, publish_without_overwrite)
}

fn copy_file_as_using(
    source: &Path,
    target: &Path,
    control: &dyn Control,
    publish: impl FnOnce(&Path, &Path) -> Result<Publication, FsError>,
) -> Result<Vec<String>, FsError> {
    let mut report = OpReport::default();
    let result = copy_file_with_publisher(
        source,
        target,
        control,
        &mut report,
        false,
        None,
        VerifyMode::Off,
        publish,
    );
    match result {
        Err(error) if !report.parts_left.is_empty() => Err(FsError::WithTemporary {
            cause: Box::new(error),
            temporary: report.parts_left[0].clone(),
        }),
        Err(error) => Err(error),
        Ok(true) => Ok(report.notes),
        Ok(false) if !report.parts_left.is_empty() => Err(FsError::WithTemporary {
            cause: Box::new(FsError::Canceled),
            temporary: report.parts_left[0].clone(),
        }),
        Ok(false) => Err(FsError::Canceled),
    }
}

/// Сброс каталога после `rename`/`create` внутри него. Ошибки не важны: не каждая
/// файловая система это умеет (Windows не открывает каталог как файл), а копия уже на месте.
fn sync_dir(dir: &Path) {
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

/// Результат публикации: после hard link временное имя не удаляется по потенциально
/// подменённому пути и должно быть названо в отчёте об успехе.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Publication {
    Renamed,
    Linked(PathBuf),
}

pub(crate) fn retained_temporary_note(path: &Path) -> String {
    format!(
        "файл опубликован; проверьте временное имя {} (оно могло быть подменено и содержать данные)",
        path.display()
    )
}

impl Publication {
    pub(crate) fn notes(self) -> Vec<String> {
        match self {
            Self::Renamed => Vec::new(),
            Self::Linked(path) => vec![retained_temporary_note(&path)],
        }
    }
}

/// Проверка после успешного системного вызова обнаруживает часть подмен временного имени.
/// Она не атомарна с публикацией и не доказывает отсутствие ABA или последующих изменений.
pub(crate) fn verify_published(
    written: &Snapshot,
    target: &Path,
    notes: &[String],
) -> Result<(), FsError> {
    if let Ok(actual) = snapshot(target) {
        // Windows использует путь как FileId: после публикации он заведомо другой.
        // Сравниваем доступные метаданные, но они не доказывают идентичность объекта.
        let same =
            if matches!(&written.id, FileId::Path(_)) && matches!(&actual.id, FileId::Path(_)) {
                written.is_dir == actual.is_dir
                    && written.is_symlink == actual.is_symlink
                    && written.size == actual.size
                    && written.modified == actual.modified
                    && written
                        .created
                        .zip(actual.created)
                        .is_none_or(|(a, b)| a == b)
            } else {
                written.same_element(&actual)
            };
        if same {
            return Ok(());
        }
    }
    let details = if notes.is_empty() {
        String::new()
    } else {
        format!("; {}", notes.join("; "))
    };
    Err(FsError::Io {
        path: Some(target.to_path_buf()),
        message: format!(
            "публикация выполнена, но назначение не совпало с записанной частью или не проверено; проверьте назначение {} и временное имя {}{}; автоматического отката нет",
            target.display(),
            written.path.display(),
            details
        ),
    })
}

/// Публикация без перезаписи: сначала атомарное переименование, где оно поддержано,
/// затем hard link. Ни один путь не заменяет чужое имя и не показывает неполную часть.
pub(crate) fn publish_without_overwrite(
    part: &Path,
    target: &Path,
) -> Result<Publication, FsError> {
    if let Some(result) = atomic_rename_no_replace(part, target) {
        return result.map(|()| Publication::Renamed).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                FsError::AlreadyExists { path: target.to_path_buf() }
            } else {
                FsError::Io {
                    path: Some(target.to_path_buf()),
                    message: format!("ошибка публикации без замены: {error}; результат может быть неизвестен, проверьте назначение {} и временную часть {}", target.display(), part.display()),
                }
            }
        });
    }
    publish_without_overwrite_with(part, target, |part, target| {
        std::fs::hard_link(part, target)
    })
}

fn publish_without_overwrite_with<F>(
    part: &Path,
    target: &Path,
    link: F,
) -> Result<Publication, FsError>
where
    F: FnOnce(&Path, &Path) -> std::io::Result<()>,
{
    match link(part, target) {
        // Имя могли заменить после создания ссылки. Результат уже опубликован;
        // не удаляем потенциально чужую запись и не выдаём успех за ошибку.
        Ok(()) => Ok(Publication::Linked(part.to_path_buf())),
        // Конфликт ничего не говорит о том, что теперь лежит по временному имени.
        // Убирать его по пути нельзя: за время копирования запись могли подменить.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(FsError::from_io(&error, target))
        }
        Err(error) => Err(FsError::Io {
            path: Some(target.to_path_buf()),
            message: format!(
                "ошибка публикации без перезаписи: {error}; результат может быть неизвестен, проверьте назначение {} и временную часть {}",
                target.display(),
                part.display()
            ),
        }),
    }
}

/// Запись источника во временное имя. `cancelled` — проверка отмены перед каждым блоком, вынесена
/// параметром, чтобы звать её детерминированно: иначе гонка «отменил ровно посередине» делала бы
/// тест плавающим.
#[cfg(test)]
fn write_part(
    source: &Path,
    part: PathBuf,
    control: &dyn Control,
    report: &mut OpReport,
    verify: VerifyMode,
) -> Result<(PathBuf, bool), FsError> {
    write_part_checked(source, part, control, report, verify)
        .map(|(path, complete, _)| (path, complete))
}

fn write_part_checked(
    source: &Path,
    part: PathBuf,
    control: &dyn Control,
    report: &mut OpReport,
    verify: VerifyMode,
) -> Result<(PathBuf, bool, Option<Snapshot>), FsError> {
    // На Linux тип и личность проверяются на закреплённом дескрипторе, не по двум именам.
    let mut input = open_regular_for_copy(source)?;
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
    // Свёртки считаются по ходу записи: байты уже в руках, второго чтения источника нет.
    let mut crc = crc32fast::Hasher::new();
    // Черта нужна для `new`: у `sha2::Sha256` это метод типажа `Digest`.
    use sha2::Digest as _;
    let mut sha = sha2::Sha256::new();
    let mut written_bytes = 0u64;
    loop {
        if control.is_cancelled() {
            drop(output);
            return Ok((part, false, None));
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
        if verify.on() {
            crc.update(&buffer[..read]);
            sha.update(&buffer[..read]);
            written_bytes += read as u64;
        }
        // Счётчик двигается после записи блока: прогресс не обгоняет диск.
        control.add_bytes(read as u64);
    }
    // Права меняем на открытом дескрипторе созданного файла, а не на имени части:
    // путь могли заменить ссылкой на чужой файл во время копирования.
    if let Ok(metadata) = input.metadata()
        && let Err(error) = output.set_permissions(metadata.permissions())
    {
        leftover!(FsError::from_io(&error, &part));
    }
    // 4. Сброс: без него публикация могла бы показать пустой файл после сбоя питания.
    if let Err(error) = output.sync_all() {
        leftover!(FsError::from_io(&error, &part));
    }
    let metadata = match output.metadata() {
        Ok(metadata) => metadata,
        Err(error) => leftover!(FsError::from_io(&error, &part)),
    };
    let written_shot = snapshot_from_metadata(&part, &metadata);
    if !written_shot.still_same() {
        leftover!(FsError::ElementChanged { path: part.clone() });
    }
    // Проверка после записи: читаем **назначение** заново и сверяем с тем, что прочитали
    // из источника. Дешёвая часть — размер — сверяется всегда, когда проверка включена.
    if verify.on() {
        let expected_crc = format!("{:08X}", crc.finalize());
        let expected_sha = sha
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<String>();
        use std::io::{Seek, SeekFrom};
        if let Err(error) = output.seek(SeekFrom::Start(0)) {
            leftover!(FsError::from_io(&error, &part));
        }
        let stored = match crate::digest::checksums_from_reader(&mut output, &part, control) {
            Ok(stored) => stored,
            // Отмена на втором чтении — такая же отмена, как во время записи: вызывающий
            // назовёт остаток в `parts_left`, а не потеряет его вместе с голой ошибкой.
            Err(FsError::Canceled) => return Ok((part, false, None)),
            // Ошибка чтения проверки тоже оставляет часть на диске: она обязана попасть в отчёт.
            Err(error) => leftover!(error),
        };
        let mismatch = if stored.size != written_bytes {
            Some(VerifyWhat::Size {
                written: written_bytes,
                stored: stored.size,
            })
        } else if verify == VerifyMode::SizeCrc32 && stored.crc32 != expected_crc {
            Some(VerifyWhat::Crc32 {
                written: expected_crc,
                stored: stored.crc32,
            })
        } else if verify == VerifyMode::SizeSha256 && stored.sha256 != expected_sha {
            Some(VerifyWhat::Sha256 {
                written: expected_sha,
                stored: stored.sha256,
            })
        } else {
            None
        };
        if let Some(what) = mismatch {
            // Публикации не было: имя назначения свободно, а недописанная часть остаётся видимой и
            // названной — «не совпало» не значит «ничего не осталось» (`FS-SAFETY.md` §1.5).
            report.parts_left.push(part.clone());
            report.verify_failed.push(VerifyFailure {
                path: part.clone(),
                what: what.clone(),
            });
            return Err(FsError::VerifyFailed {
                source: source.to_path_buf(),
                target: part,
                what,
            });
        }
    }
    // Закрываем дескриптор до снимка: на Windows `close` может обновить время изменения,
    // и тогда публикация «не совпадёт» с частью, которую мы только что записали.
    drop(output);
    let written_shot = match snapshot_closed(&part, &written_shot) {
        Ok(shot) => shot,
        Err(error) => leftover!(error),
    };
    Ok((part, true, Some(written_shot)))
}

/// Эксклюзивное создание файла: `create_new`, на Unix — 0600 (содержимое не читает никто).
/// `read` — нужен ли дескриптору доступ на чтение (временные части копии).
pub(crate) fn create_new_private(path: &Path, read: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(read).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Эксклюзивное создание временного файла: 0600 на Unix, без следования ссылкам.
fn create_part(part: &Path) -> Result<(PathBuf, std::fs::File), FsError> {
    let mut candidate = part.to_path_buf();
    for _ in 0..64 {
        match create_new_private(&candidate, true) {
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

/// Замена: старое имя переносится в резерв атомарно без замены, затем готовая часть занимает
/// свободное имя тем же способом. Без такого механизма отказываем до снятия назначения.
#[cfg(test)]
fn publish(part: &Path, target: &Path) -> Result<Vec<String>, FsError> {
    publish_with(part, target, |_| {})
}

/// Сверить подтверждённое назначение и записанную часть также после резервирования.
pub(crate) fn publish_guarded(
    part: &Path,
    target: &Path,
    expected: Option<&Snapshot>,
    written: Option<&Snapshot>,
) -> Result<Vec<String>, FsError> {
    publish_with_rename_guarded(
        part,
        target,
        |_| {},
        |_| {},
        atomic_rename_no_replace,
        expected,
        written,
    )
}

/// Окно после резервирования — для тестов конкурирующего изменения назначения.
#[cfg(test)]
fn publish_with<F: FnOnce(&Path)>(
    part: &Path,
    target: &Path,
    between: F,
) -> Result<Vec<String>, FsError> {
    publish_with_hooks(part, target, |_| {}, between)
}

#[cfg(test)]
fn publish_with_hooks<B, F>(
    part: &Path,
    target: &Path,
    before_backup: B,
    between: F,
) -> Result<Vec<String>, FsError>
where
    B: FnOnce(&Path),
    F: FnOnce(&Path),
{
    publish_with_rename(
        part,
        target,
        before_backup,
        between,
        atomic_rename_no_replace,
    )
}

#[cfg(test)]
fn publish_with_rename<B, F, R>(
    part: &Path,
    target: &Path,
    before_backup: B,
    between: F,
    rename: R,
) -> Result<Vec<String>, FsError>
where
    B: FnOnce(&Path),
    F: FnOnce(&Path),
    R: FnMut(&Path, &Path) -> Option<std::io::Result<()>>,
{
    publish_with_rename_guarded(part, target, before_backup, between, rename, None, None)
}

fn publish_with_rename_guarded<B, F, R>(
    part: &Path,
    target: &Path,
    before_backup: B,
    between: F,
    mut rename: R,
    expected: Option<&Snapshot>,
    written: Option<&Snapshot>,
) -> Result<Vec<String>, FsError>
where
    B: FnOnce(&Path),
    F: FnOnce(&Path),
    R: FnMut(&Path, &Path) -> Option<std::io::Result<()>>,
{
    let target_shot = match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() => {
            return Err(FsError::IsADirectory {
                path: target.to_path_buf(),
            });
        }
        Ok(meta) => snapshot_from_metadata(target, &meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected.is_some() => {
            return Err(FsError::ElementChanged {
                path: target.to_path_buf(),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return publish_without_overwrite(part, target).map(Publication::notes);
        }
        Err(error) => return Err(FsError::from_io(&error, target)),
    };
    if expected.is_some_and(|seen| !seen.same_element(&target_shot)) {
        return Err(FsError::ElementChanged {
            path: target.to_path_buf(),
        });
    }
    let parent = target.parent().unwrap_or(Path::new("."));
    let backup = backup_path(parent);
    before_backup(&backup);
    match rename(target, &backup) {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            return Err(FsError::Io {
                path: Some(target.to_path_buf()),
                message: format!(
                    "ошибка переноса в резерв ({error}); результат может быть неизвестен, проверьте назначение {} и резервное имя {}",
                    target.display(),
                    backup.display()
                ),
            });
        }
        None => {
            return Err(FsError::Io {
                path: Some(target.to_path_buf()),
                message:
                    "замена недоступна без атомарного переноса в резерв; назначение не снималось"
                        .to_string(),
            });
        }
    }
    between(target);
    // Резерв мог быть подменён после переноса. Не удаляем и не восстанавливаем его по имени:
    // проверка и следующая операция всё равно не атомарны. Все пути называем как кандидаты.
    let backup_meta = std::fs::symlink_metadata(&backup).map_err(|error| FsError::Io {
        path: Some(backup.clone()),
        message: format!("не удалось прочитать резерв ({error}); проверьте резервное имя {} и назначение {} (имена могли быть подменены)", backup.display(), target.display()),
    })?;
    let failed = |reason: String| FsError::Io {
        path: Some(backup.clone()),
        message: format!(
            "замена не удалась ({reason}); проверьте резервное имя {} и назначение {} (имена могли быть подменены)",
            backup.display(),
            target.display()
        ),
    };
    if !target_shot.same_element(&snapshot_from_metadata(&backup, &backup_meta)) {
        return Err(failed(
            "резерв не совпадает с выбранным назначением".to_string(),
        ));
    }
    if written.is_some_and(|shot| !shot.still_same()) {
        return Err(failed(format!(
            "временная часть изменилась: {}",
            part.display()
        )));
    }
    match rename(part, target) {
        Some(Ok(())) => Ok(forget_backup(&backup, &target_shot).into_iter().collect()),
        Some(Err(error)) => Err(failed(error.to_string())),
        None => Err(failed("атомарная публикация недоступна".to_string())),
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> Result<(), FsError> {
    std::os::unix::fs::symlink(target, link).map_err(|error| FsError::from_io(&error, link))
}

#[cfg(windows)]
fn symlink(target: &Path, link: &Path) -> Result<(), FsError> {
    // Windows различает ссылки на файл и на каталог, поэтому тип берём у цели.
    // Относительная цель разрешается от каталога новой ссылки, а не от текущего
    // каталога процесса. Junction на каталог копируется как символическая
    // ссылка на каталог: для обхода это та же запись, но не junction.
    // Создание требует прав на символические ссылки (администратор или режим
    // разработчика); без них — честная ошибка ОС, источник и назначение целы.
    // Висячая ссылка: тип угадывается как файл — цели нет, спрашивать некого.
    let resolved = if target.is_absolute() {
        target.to_path_buf()
    } else {
        link.parent()
            .map(|parent| parent.join(target))
            .unwrap_or_else(|| target.to_path_buf())
    };
    let target_is_dir = std::fs::metadata(&resolved).is_ok_and(|meta| meta.is_dir());
    let result = if target_is_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    result.map_err(|error| FsError::from_io(&error, link))
}

#[cfg(not(any(unix, windows)))]
fn symlink(_target: &Path, link: &Path) -> Result<(), FsError> {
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

/// Убрать резерв прежней версии после **успешной** публикации.
///
/// Прежняя версия — не мусор до тех пор, пока новая не опубликована и не проверена; после этого
/// она просто повод для копий, которые копятся рядом с файлом человека при каждой перезаписи.
/// Поэтому резерв убирается, но только тот самый: имя сверяется со снимком перенесённого файла, и
/// при расхождении (имя подменили) не удаляется ничего. На Windows снимок хранит том и файловый
/// индекс, поэтому резерв после `rename` остаётся тем же элементом. Проверка не атомарна с `unlink` —
/// это тот же предел, что и у всякой работы по имени (`docs/FS-SAFETY.md`).
///
/// `None` — резерв убран или его уже не было; `Some(текст)` — резерв остался, и его имя названо.
pub(crate) fn forget_backup(backup: &Path, expected: &Snapshot) -> Option<String> {
    let meta = match std::fs::symlink_metadata(backup) {
        Ok(meta) => meta,
        // Резерва нет — убирать нечего: это не ошибка и не повод для предупреждения.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            return Some(format!(
                "резерв {} остался: его не прочитать ({error}); проверьте вручную",
                backup.display()
            ));
        }
    };
    if !expected.same_element(&snapshot_from_metadata(backup, &meta)) {
        return Some(format!(
            "резерв {} остался: имя изменилось, чужие данные не удаляем; проверьте вручную",
            backup.display()
        ));
    }
    match std::fs::remove_file(backup) {
        Ok(()) => None,
        Err(error) => Some(format!(
            "резерв {} остался: убрать не удалось ({error}); проверьте вручную",
            backup.display()
        )),
    }
}

/// Имя резервной копии старой версии при перезаписи (`publish`). Отдельный суффикс —
/// не `tn-part`: остатки `.tn-part-*` — недописанные копии, и «Убрать остатки» удаляет
/// их по команде человека; старая версия файла — это **чужие данные**, и уборщик не должен
/// видеть их в своём списке (аудит 011, 3.5). Упади процесс между двумя `rename`, старая
/// версия останется под этим именем — узнаваемым и не попадающим ни в один авто-список.
pub(crate) fn backup_path(parent: &Path) -> PathBuf {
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

/// Одна реализация на весь крéйт: байты имени живут в `names`, чтобы сравнение каталогов,
/// переименование и разбиение имён не заводили каждый свою копию правила.
fn name_bytes(name: &std::ffi::OsStr) -> Vec<u8> {
    crate::names::name_key(name)
}

fn name_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    crate::names::name_from_key(bytes)
}

/// Убрать с конца один знак: байты-продолжения UTF-8 уходят вместе с ведущим, чтобы укороченное
/// имя не заканчивалось половиной знака. `false` — уже пусто.
fn pop_char(bytes: &mut Vec<u8>) -> bool {
    // Знак отрезается целиком: сначала байты-продолжения, затем ведущий. Прежде первым снимался
    // последний байт, и у знака из двух байтов оставался ведущий — на диск уходило имя с половиной
    // знака: ФС его примет, а редактор и протокол прочтут как замену. У имени вне
    // UTF-8 правило то же: байты не «исправляются», но и не рвутся посередине знака.
    while bytes.last().is_some_and(|byte| (0x80..0xC0).contains(byte)) {
        bytes.pop();
    }
    bytes.pop();
    !bytes.is_empty()
}

// удаление

/// Как удалять (`FS-SAFETY.md` §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    Trash,
    Permanent,
}

/// Временный общий отказ для UI и всех файловых дверей без опасного fallback.
/// Отказ корзины: только там, где её нет (не-Unix) или куда спецификация не пускает.
pub fn trash_removal_unavailable() -> FsError {
    FsError::Unsupported {
        what: "удаление в корзину временно отключено: нет проверенного безопасного переноса",
    }
}

/// Экспериментальная первая фаза необратимого удаления каталога на Linux.
/// Выбранное дерево переносится в приватный каталог на том же томе, но пока НЕ удаляется.
/// Эта функция не подключена к UI и не обещает защиту от враждебного процесса того же UID:
/// и между проверкой источника и rename, и при последующем обходе остаются гонки имён.
/// Каталог и исходный родитель должны быть доверенными; проверка прав не заменяет эту модель.
// Функция вызывается только тестами прототипа: с `allow(dead_code)` она жила бы и в сборке
// без тестов, где её никто не зовёт, и `allow` прятал бы это от компилятора. `cfg` говорит
// правду прямо: сборка без тестов её не содержит — там она мёртвая по определению.
// Тот же приём, что у помощников удаления (`cfg(any(not(linux), test))`).
#[cfg(all(target_os = "linux", feature = "experimental-linux-delete", test))]
fn stage_directory_for_deletion(
    given: &Confirmed,
    control: &dyn Control,
    before_rename: impl FnOnce(),
) -> Result<OpReport, FsError> {
    use rustix::fs::{self, Mode, OFlags, RenameFlags};
    let source = &given.path;
    if source != &given.shot.path
        || !given.shot.is_dir
        || given.shot.is_symlink
        || given.tree.is_none()
    {
        return Err(FsError::Unsupported {
            what: "экспериментальная подготовка удаления требует подтверждённый каталог",
        });
    }
    if control.is_cancelled() {
        return Err(FsError::Canceled);
    }
    if !given.shot.still_same()
        || tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT)?
            != *given.tree.as_ref().ok_or(FsError::ElementChanged {
                path: source.clone(),
            })?
    {
        return Err(FsError::ElementChanged {
            path: source.clone(),
        });
    }
    let parent = source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = source.file_name().ok_or_else(|| FsError::Io {
        path: Some(source.clone()),
        message: "у каталога нет имени".into(),
    })?;
    let io_error =
        |error: rustix::io::Errno| std::io::Error::from_raw_os_error(error.raw_os_error());
    let parent_fd = std::fs::File::from(
        fs::open(
            parent,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| FsError::from_io(&io_error(error), parent))?,
    );
    let parent_metadata = parent_fd
        .metadata()
        .map_err(|error| FsError::from_io(&error, parent))?;
    let parent_id = snapshot_from_metadata(parent, &parent_metadata).id;
    let parent_matches = || {
        std::fs::metadata(parent).ok().is_some_and(|metadata| {
            metadata.is_dir() && snapshot_from_metadata(parent, &metadata).id == parent_id
        })
    };
    if !parent_matches() {
        return Err(FsError::ElementChanged {
            path: parent.to_path_buf(),
        });
    }
    let mut created = None;
    for _ in 0..64 {
        let stage = temporary_path(parent, "delete");
        let Some(stage_name) = stage.file_name() else {
            continue;
        };
        match fs::mkdirat(&parent_fd, stage_name, Mode::from_raw_mode(0o700)) {
            Ok(()) => {
                created = Some(stage);
                break;
            }
            Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                // На удалённой ФС отказ не доказывает, что mkdir не был выполнен.
                let mut report = OpReport::default();
                report.possibly_changed.push(stage.clone());
                report.error = Some(FsError::from_io(&io_error(error), &stage));
                return Ok(report);
            }
        }
    }
    let stage = created.ok_or_else(|| FsError::Io {
        path: Some(parent.to_path_buf()),
        message: "не удалось создать место подготовки удаления".into(),
    })?;
    let mut report = OpReport::default();
    report.created.push(stage.clone());
    let destination = stage.join("item");
    report.notes.push(format!(
        "служебный каталог подготовки: {}; ничего автоматически не удаляется",
        stage.display()
    ));
    let stage_name = match stage.file_name() {
        Some(name) => name,
        None => {
            report.error = Some(FsError::Io {
                path: Some(stage.clone()),
                message: "нет имени служебного каталога".into(),
            });
            return Ok(report);
        }
    };
    let operation = (|| -> Result<(), FsError> {
        let stage_fd = std::fs::File::from(
            fs::openat(
                &parent_fd,
                stage_name,
                OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| FsError::from_io(&io_error(error), &stage))?,
        );
        let stage_metadata = stage_fd
            .metadata()
            .map_err(|error| FsError::from_io(&error, &stage))?;
        let stage_id = snapshot_from_metadata(&stage, &stage_metadata).id;
        let stage_matches = || {
            snapshot(&stage)
                .is_ok_and(|shot| shot.is_dir && !shot.is_symlink && shot.id == stage_id)
        };
        if !parent_matches()
            || !stage_matches()
            || !given.shot.still_same()
            || tree_snapshot_with(source, control, TREE_SNAPSHOT_LIMIT)?
                != *given.tree.as_ref().ok_or(FsError::ElementChanged {
                    path: source.clone(),
                })?
        {
            return Err(FsError::ElementChanged {
                path: source.clone(),
            });
        }
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        before_rename();
        // Ошибка носителя после системного вызова может иметь неопределённый результат.
        if let Err(error) =
            fs::renameat_with(&parent_fd, name, &stage_fd, "item", RenameFlags::NOREPLACE)
        {
            OpReport::name_once(&mut report.possibly_changed, source);
            OpReport::name_once(&mut report.possibly_changed, &destination);
            return Err(FsError::Io {
                path: Some(source.clone()),
                message: format!(
                    "перенос в подготовку удаления завершился ошибкой ({}); проверьте источник {} и служебное место {}",
                    io_error(error),
                    source.display(),
                    destination.display()
                ),
            });
        }
        if !parent_matches()
            || !stage_matches()
            || !moved_matches(&given.shot, &destination, given.tree.as_deref(), control)
        {
            OpReport::name_once(&mut report.possibly_changed, source);
            OpReport::name_once(&mut report.possibly_changed, &destination);
            return Err(uncertain_rename_error(source, &destination, None));
        }
        report.moved.push((source.clone(), destination.clone()));
        // На этом прототип останавливается: удаление и очистка staging не реализованы.
        Err(FsError::Unsupported {
            what: "каталог только перенесён в подготовку; окончательное удаление ещё не реализовано",
        })
    })();
    if let Err(error) = operation {
        report.error = Some(error);
    }
    Ok(report)
}

/// Что снято сверх выбранного пути: вложенные записи рекурсивного удаления.
#[derive(Clone, Copy, Debug, Default)]
struct Nested {
    files: usize,
    dirs: usize,
    bytes: u64,
}

/// Снятый элемент: снимок (для счёта в отчёте) и то, что снялось внутри него.
struct RemovedItem {
    shot: Snapshot,
    nested: Nested,
    notes: Vec<String>,
}

impl RemovedItem {
    fn only(shot: Snapshot) -> Self {
        Self {
            shot,
            nested: Nested::default(),
            notes: Vec::new(),
        }
    }
}

/// Удаление: корзина временно отключена; окончательное — только по явному требованию,
/// для файлов, пустых и непустых каталогов.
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
    if mode == DeleteMode::Trash {
        return crate::trashbin::put(paths, control);
    }
    remove_with(paths, mode, control, |path, mode| {
        remove_one(path, mode, control)
    })
}

fn remove_with(
    paths: &[PathBuf],
    mode: DeleteMode,
    control: &dyn Control,
    mut remove: impl FnMut(&Path, DeleteMode) -> Result<RemovedItem, RemoveFailure>,
) -> Result<OpReport, FsError> {
    let mut report = OpReport::default();
    for path in paths {
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        match remove(path, mode) {
            Ok(item) => {
                count_removed(&mut report, &item);
                report.removed.push(path.clone());
                control.add_file();
                control.add_bytes(
                    item.nested.bytes
                        + if item.shot.is_dir {
                            0
                        } else {
                            item.shot.size
                        },
                );
            }
            Err(failure) => return finish_remove_error(report, path, failure),
        }
    }
    Ok(report)
}

/// Удаление выбранного элемента: `targets` — пары «путь + снимок на момент выбора»
/// (`FS-SAFETY.md` §3). Перед каждым удалением снимок сверяется: если по пути уже
/// другой элемент, удаление встаёт с `element-changed`, а не снимает «то, что сейчас по пути».
/// Стоп на первом расхождении: отчёт называет, что удалено, а что осталось.
///
/// Linux окончательно удаляет через `renameat2(NOREPLACE)` в приватный карантин и повторную
/// сверку; вложенные записи удаляются тем же способом в локальном stage каталога. Не-Linux ветка
/// остаётся path-based, а same-UID/уже открытые дескрипторы не изолируются. Корзина — отдельный
/// путь (`trashbin.rs`).
pub fn remove_exact(
    targets: &[Confirmed],
    mode: DeleteMode,
    control: &dyn Control,
) -> Result<OpReport, FsError> {
    let paths: Vec<PathBuf> = targets.iter().map(|given| given.path.clone()).collect();
    refuse_busy(&paths)?;
    if mode == DeleteMode::Trash {
        return crate::trashbin::put_exact(targets, control);
    }
    remove_exact_with(targets, mode, control, |path, given, mode| {
        remove_one_checked(path, Some(given), mode, control)
    })
}

fn remove_exact_with(
    targets: &[Confirmed],
    mode: DeleteMode,
    control: &dyn Control,
    mut remove: impl FnMut(&Path, &Confirmed, DeleteMode) -> Result<RemovedItem, RemoveFailure>,
) -> Result<OpReport, FsError> {
    let mut report = OpReport::default();
    for given in targets {
        let path = &given.path;
        if control.is_cancelled() {
            report.canceled = true;
            return Ok(report);
        }
        match remove(path, given, mode) {
            Ok(item) => {
                count_removed(&mut report, &item);
                report.removed.push(path.clone());
                control.add_file();
                control.add_bytes(
                    item.nested.bytes
                        + if item.shot.is_dir {
                            0
                        } else {
                            item.shot.size
                        },
                );
            }
            Err(failure) => return finish_remove_error(report, path, failure),
        }
    }
    Ok(report)
}

/// Ошибка до вызова удаления не означает изменений; после вызова итог может быть неизвестен.
/// Ошибка в коробке: `FsError` сам по себе велик, и без этого `Result` раздувается на каждом
/// возврате (`clippy::result_large_err`).
struct RemoveFailure {
    error: Box<FsError>,
    possible_change: bool,
    notes: Vec<String>,
}
impl From<FsError> for RemoveFailure {
    fn from(error: FsError) -> Self {
        Self {
            error: Box::new(error),
            possible_change: false,
            notes: Vec::new(),
        }
    }
}
impl RemoveFailure {
    fn uncertain(error: FsError) -> Self {
        Self {
            error: Box::new(error),
            possible_change: true,
            notes: Vec::new(),
        }
    }
}

/// Счёт удалённого: выбранный элемент плюс то, что снялось внутри него.
fn count_removed(report: &mut OpReport, item: &RemovedItem) {
    if item.shot.is_dir {
        report.dirs += 1;
    } else {
        report.files += 1;
        report.bytes += item.shot.size;
    }
    report.files += item.nested.files;
    report.dirs += item.nested.dirs;
    report.bytes += item.nested.bytes;
    for note in &item.notes {
        OpReport::name_once_note(&mut report.notes, note);
    }
}

fn finish_remove_error(
    mut report: OpReport,
    path: &Path,
    failure: RemoveFailure,
) -> Result<OpReport, FsError> {
    if failure.possible_change {
        report.possibly_changed.push(path.to_path_buf());
    }
    for note in failure.notes {
        OpReport::name_once_note(&mut report.notes, &note);
    }
    // Отмена посреди дерева: часть уже снята, и отчёт обязан это сказать.
    if matches!(*failure.error, FsError::Canceled) {
        report.canceled = true;
    }
    if report.has_effects() {
        report.error = Some(*failure.error);
        Ok(report)
    } else {
        Err(*failure.error)
    }
}

/// Один путь: снимок (тот ли элемент) и удаление. Снимок возвращается для счёта в отчёте.
fn remove_one(
    path: &Path,
    mode: DeleteMode,
    control: &dyn Control,
) -> Result<RemovedItem, RemoveFailure> {
    remove_one_checked(path, None, mode, control)
}

/// Снимок (тот ли элемент) и удаление; с обязательством — элемент по пути должен быть тем самым,
/// что выбрал человек.
fn remove_one_checked(
    path: &Path,
    expected: Option<&Confirmed>,
    mode: DeleteMode,
    control: &dyn Control,
) -> Result<RemovedItem, RemoveFailure> {
    #[cfg(target_os = "linux")]
    {
        remove_one_checked_linux_with(path, expected, mode, control, || {}, || {})
    }
    #[cfg(not(target_os = "linux"))]
    {
        remove_one_checked_with(path, expected, mode, control, remove_directory)
    }
}

/// Linux: удерживаем родителя и сначала атомарно переносим выбранную запись в приватный
/// sibling-каталог (0700), затем сверяем её inode и только после этого удаляем. Исходное имя
/// сохраняется внутри `.tn-delete-stage-*`, чтобы остаток после аварийного завершения был
/// распознаваем. Подмена исходного имени обнаруживается и возвращается без перезаписи. Каталог
/// родителя с group/world-write без sticky bit отвергается.
///
/// `unlinkat` по-прежнему принимает имя, не ожидаемый inode: same-UID процесс может заменить
/// staged entry после проверки, и будет снята новая запись. Cleanup stage также сравнивает inode
/// перед `unlinkat(REMOVEDIR)`, но окно остаётся: удалится только пустая замена, непустая вернёт
/// `ENOTEMPTY`. `0700` не изолирует процесс с теми же правами/доступом через FD; принятая модель
/// угроз считает same-UID доверенным и не обещает защиту от него. Non-Linux путь остаётся отдельным риском по пути.
#[cfg(target_os = "linux")]
fn remove_one_checked_linux_with(
    path: &Path,
    expected: Option<&Confirmed>,
    mode: DeleteMode,
    control: &dyn Control,
    before_check: impl FnOnce(),
    before_unlink: impl FnOnce(),
) -> Result<RemovedItem, RemoveFailure> {
    use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
    use rustix::io::Errno;
    use std::os::unix::fs::MetadataExt;
    if mode == DeleteMode::Trash {
        return Err(trash_removal_unavailable().into());
    }
    let name = path.file_name().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "удаление корня или пути без имени запрещено".to_string(),
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let io_error =
        |error: rustix::io::Errno| std::io::Error::from_raw_os_error(error.raw_os_error());
    let parent_fd = std::fs::File::from(
        fs::open(
            parent,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| FsError::from_io(&io_error(error), parent))?,
    );
    let parent_meta = parent_fd
        .metadata()
        .map_err(|error| FsError::from_io(&error, parent))?;
    let parent_id = snapshot_from_metadata(parent, &parent_meta).id;
    let parent_matches = || {
        std::fs::metadata(parent).ok().is_some_and(|current| {
            current.is_dir() && snapshot_from_metadata(parent, &current).id == parent_id
        })
    };
    if !parent_matches() {
        return Err(FsError::ElementChanged {
            path: parent.to_path_buf(),
        }
        .into());
    }
    let shot = snapshot(path)?;
    if let Some(expected) = expected {
        if expected.path.as_path() != path || !expected.shot.same_element(&shot) {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            }
            .into());
        }
        if let Some(before) = &expected.tree
            && &tree_snapshot_with(path, control, TREE_SNAPSHOT_LIMIT)? != before
        {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            }
            .into());
        }
    }
    before_check();
    let handle = std::fs::File::from(
        fs::openat(
            &parent_fd,
            name,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| FsError::from_io(&io_error(error), path))?,
    );
    let opened = handle
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !parent_matches()
        || !shot.same_element(&snapshot_from_metadata(path, &opened))
        || !shot.still_same()
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        }
        .into());
    }

    let (stage_path, stage_name, stage_fd) = create_linux_delete_stage(&parent_fd, parent)?;
    let cleanup_stage = |failure: RemoveFailure| {
        cleanup_empty_delete_stage(failure, &parent_fd, &stage_name, &stage_fd, &stage_path)
    };
    if !parent_matches() {
        let failure = FsError::ElementChanged {
            path: parent.to_path_buf(),
        };
        return Err(cleanup_stage(failure.into()));
    }

    // Тестовый seam теперь стоит непосредственно перед атомарным карантинным rename.
    before_unlink();
    if !parent_matches() {
        let failure = FsError::ElementChanged {
            path: parent.to_path_buf(),
        };
        return Err(cleanup_stage(failure.into()));
    }

    // В карантине сохраняем исходное имя: после сбоя посреди удаления остаток узнаваем
    // и восстанавливается из скрытого служебного каталога.
    let staged_name = name;
    if let Err(error) = fs::renameat_with(
        &parent_fd,
        name,
        &stage_fd,
        staged_name,
        RenameFlags::NOREPLACE,
    ) {
        if error == Errno::NOENT {
            let failure = FsError::ElementChanged {
                path: path.to_path_buf(),
            };
            return Err(cleanup_stage(failure.into()));
        }
        let io = io_error(error);
        let failure = RemoveFailure::uncertain(FsError::Io {
            path: Some(path.to_path_buf()),
            message: format!(
                "атомарная подготовка удаления завершилась ошибкой ({io}); проверьте источник {} и служебное место {}",
                path.display(),
                stage_path.display()
            ),
        });
        return Err(cleanup_stage(failure));
    }

    let staged_path = stage_path.join(Path::new(staged_name));
    let restore_staged = || {
        restore_linux_staged_entry(
            &stage_fd,
            staged_name,
            &parent_fd,
            name,
            &stage_name,
            &stage_path,
            path,
            &staged_path,
        )
    };
    let staged_handle = match fs::openat(
        &stage_fd,
        staged_name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => std::fs::File::from(fd),
        Err(error) => {
            let restore = restore_staged();
            return match restore {
                Ok(()) => Err(FsError::from_io(&io_error(error), path).into()),
                Err(failure) => Err(failure),
            };
        }
    };
    let staged_meta = match staged_handle.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            let restore = restore_staged();
            return match restore {
                Ok(()) => Err(FsError::from_io(&error, path).into()),
                Err(failure) => Err(failure),
            };
        }
    };
    if !shot.same_element(&snapshot_from_metadata(path, &staged_meta)) {
        restore_staged()?;
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        }
        .into());
    }
    if !parent_matches() {
        restore_staged()?;
        return Err(FsError::ElementChanged {
            path: parent.to_path_buf(),
        }
        .into());
    }

    if let Some(expected) = expected
        && let Some(before_tree) = &expected.tree
    {
        match tree_matches_after_move(before_tree, path, &staged_path, control) {
            Ok(true) => {}
            Ok(false) => {
                restore_staged()?;
                return Err(FsError::ElementChanged {
                    path: path.to_path_buf(),
                }
                .into());
            }
            Err(error) => {
                restore_staged()?;
                return Err(error.into());
            }
        }
    }
    if !parent_matches() {
        restore_staged()?;
        return Err(FsError::ElementChanged {
            path: parent.to_path_buf(),
        }
        .into());
    }

    let is_dir = shot.is_dir && !shot.is_symlink;
    let item = if is_dir {
        match fs::unlinkat(&stage_fd, staged_name, AtFlags::REMOVEDIR) {
            Ok(()) => RemovedItem::only(shot.clone()),
            Err(Errno::NOTEMPTY) => {
                match remove_tree_checked(&stage_fd, staged_name, path, &shot, control) {
                    Ok(item) => item,
                    Err(failure) => {
                        let still_staged =
                            match fs::statat(&stage_fd, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
                                Ok(_) => true,
                                Err(Errno::NOENT) => false,
                                Err(_) => true,
                            };
                        if still_staged {
                            return Err(note_staged_leftover(failure, &staged_path));
                        }
                        return Err(cleanup_stage(failure));
                    }
                }
            }
            Err(error) => {
                let io = io_error(error);
                return Err(staged_delete_failure(
                    path,
                    &staged_path,
                    format!(
                        "не удалось удалить выбранный каталог из карантина ({io}); остаток не удалён"
                    ),
                ));
            }
        }
    } else {
        if let Err(error) = fs::unlinkat(&stage_fd, staged_name, AtFlags::empty()) {
            let io = io_error(error);
            return Err(staged_delete_failure(
                path,
                &staged_path,
                format!(
                    "не удалось удалить выбранную запись из карантина ({io}); остаток не удалён"
                ),
            ));
        }
        RemovedItem::only(shot.clone())
    };

    if !parent_matches() {
        let failure = RemoveFailure::uncertain(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "выбранный объект удалён из закреплённого родителя, но путь родителя изменился; проверьте служебное место".to_string(),
        });
        return Err(cleanup_stage(failure));
    }
    if std::fs::symlink_metadata(path).is_ok() {
        let failure = RemoveFailure::uncertain(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "выбранный объект удалён, но исходное имя занято новой записью; новая запись не тронута".to_string(),
        });
        return Err(cleanup_stage(failure));
    }

    // Изменение числа ссылок может обнаружить подмену имени после проверки, но не доказывает,
    // что удалено именно выбранное имя: параллельный unlink/link меняет тот же счётчик.
    let after = match handle.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            let failure = RemoveFailure::uncertain(FsError::Io {
                path: Some(path.to_path_buf()),
                message: format!(
                    "удаление выполнено, но выбранный объект не удалось перепроверить ({error}); проверьте результат вручную"
                ),
            });
            return Err(cleanup_stage(failure));
        }
    };
    let links_match = if is_dir {
        after.nlink() == 0
    } else {
        after.nlink().checked_add(1) == Some(opened.nlink())
    };
    if !links_match {
        let failure = RemoveFailure::uncertain(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "удаление выполнено, но число ссылок выбранного объекта изменилось неожиданно; проверьте результат вручную".to_string(),
        });
        return Err(cleanup_stage(failure));
    }
    if let Err(error) = remove_linux_delete_stage(&parent_fd, &stage_name, &stage_fd, &stage_path) {
        let mut failure = staged_delete_failure(
            path,
            &stage_path,
            format!("объект удалён, но пустой служебный каталог не удалось убрать ({error})"),
        );
        failure.notes.extend(item.notes);
        return Err(failure);
    }
    Ok(item)
}

#[cfg(target_os = "linux")]
fn create_linux_delete_stage(
    parent_fd: &std::fs::File,
    parent: &Path,
) -> Result<(PathBuf, std::ffi::OsString, std::fs::File), FsError> {
    use rustix::fs::{self, AtFlags, Mode, OFlags};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let parent_meta = parent_fd
        .metadata()
        .map_err(|error| FsError::from_io(&error, parent))?;
    let parent_mode = parent_meta.permissions().mode();
    if parent_mode & 0o022 != 0 && parent_mode & 0o1000 == 0 {
        return Err(FsError::Unsupported {
            what: "безопасное окончательное удаление из общего каталога без sticky bit",
        });
    }
    let io_error =
        |error: rustix::io::Errno| std::io::Error::from_raw_os_error(error.raw_os_error());

    for _ in 0..64 {
        let stage_path = temporary_path(parent, "delete-stage");
        let Some(stage_name) = stage_path.file_name().map(|name| name.to_os_string()) else {
            continue;
        };
        match fs::mkdirat(
            parent_fd,
            stage_name.as_os_str(),
            Mode::from_raw_mode(0o700),
        ) {
            Ok(()) => {
                let stage_fd = match fs::openat(
                    parent_fd,
                    stage_name.as_os_str(),
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                ) {
                    Ok(fd) => std::fs::File::from(fd),
                    Err(error) => {
                        let io = io_error(error);
                        let _ = fs::unlinkat(parent_fd, stage_name.as_os_str(), AtFlags::REMOVEDIR);
                        return Err(FsError::from_io(&io, &stage_path));
                    }
                };
                if let Err(error) = stage_fd.set_permissions(std::fs::Permissions::from_mode(0o700))
                {
                    let _ = fs::unlinkat(parent_fd, stage_name.as_os_str(), AtFlags::REMOVEDIR);
                    return Err(FsError::from_io(&error, &stage_path));
                }
                let metadata = match stage_fd.metadata() {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        let failure = FsError::from_io(&error, &stage_path);
                        return match remove_linux_delete_stage(
                            parent_fd,
                            stage_name.as_os_str(),
                            &stage_fd,
                            &stage_path,
                        ) {
                            Ok(()) => Err(failure),
                            Err(cleanup) => Err(FsError::Io {
                                path: Some(stage_path),
                                message: format!(
                                    "не удалось проверить или убрать служебный каталог ({failure}; {cleanup})"
                                ),
                            }),
                        };
                    }
                };
                if !metadata.is_dir()
                    || metadata.uid() != rustix::process::geteuid().as_raw()
                    || metadata.permissions().mode() & 0o777 != 0o700
                {
                    let failure = FsError::ElementChanged {
                        path: stage_path.clone(),
                    };
                    return match remove_linux_delete_stage(
                        parent_fd,
                        stage_name.as_os_str(),
                        &stage_fd,
                        &stage_path,
                    ) {
                        Ok(()) => Err(failure),
                        Err(cleanup) => Err(FsError::Io {
                            path: Some(stage_path),
                            message: format!(
                                "служебный каталог изменился и не удалён ({failure}; {cleanup})"
                            ),
                        }),
                    };
                }
                return Ok((stage_path, stage_name, stage_fd));
            }
            Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(FsError::from_io(&io_error(error), &stage_path)),
        }
    }
    Err(FsError::Io {
        path: Some(parent.to_path_buf()),
        message: "не удалось создать приватное место для безопасного удаления".to_string(),
    })
}

#[cfg(target_os = "linux")]
fn remove_linux_delete_stage(
    parent_fd: &std::fs::File,
    stage_name: &std::ffi::OsStr,
    stage_fd: &std::fs::File,
    stage_path: &Path,
) -> Result<(), FsError> {
    use rustix::fs::{self, AtFlags, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;

    let named = std::fs::File::from(
        fs::openat(
            parent_fd,
            stage_name,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| {
            FsError::from_io(
                &std::io::Error::from_raw_os_error(error.raw_os_error()),
                stage_path,
            )
        })?,
    );
    let held = stage_fd
        .metadata()
        .map_err(|error| FsError::from_io(&error, stage_path))?;
    let current = named
        .metadata()
        .map_err(|error| FsError::from_io(&error, stage_path))?;
    if held.dev() != current.dev() || held.ino() != current.ino() {
        return Err(FsError::ElementChanged {
            path: stage_path.to_path_buf(),
        });
    }
    fs::unlinkat(parent_fd, stage_name, AtFlags::REMOVEDIR).map_err(|error| {
        FsError::from_io(
            &std::io::Error::from_raw_os_error(error.raw_os_error()),
            stage_path,
        )
    })
}

#[cfg(target_os = "linux")]
fn restore_linux_staged_entry(
    stage_fd: &std::fs::File,
    staged_name: &std::ffi::OsStr,
    parent_fd: &std::fs::File,
    original_name: &std::ffi::OsStr,
    stage_name: &std::ffi::OsStr,
    stage_path: &Path,
    path: &Path,
    staged_path: &Path,
) -> Result<(), RemoveFailure> {
    use rustix::fs::{RenameFlags, renameat_with};
    let restore = renameat_with(
        stage_fd,
        staged_name,
        parent_fd,
        original_name,
        RenameFlags::NOREPLACE,
    );
    if let Err(error) = restore {
        return Err(staged_delete_failure(
            path,
            staged_path,
            format!(
                "не удалось безопасно вернуть запись на исходное имя (ошибка {}); запись оставлена в карантине",
                error.raw_os_error()
            ),
        ));
    }
    remove_linux_delete_stage(parent_fd, stage_name, stage_fd, stage_path).map_err(|error| {
        staged_delete_failure(
            path,
            stage_path,
            format!("запись возвращена, но пустой карантин не удалось убрать ({error})"),
        )
    })
}

#[cfg(target_os = "linux")]
fn cleanup_empty_delete_stage(
    mut failure: RemoveFailure,
    parent_fd: &std::fs::File,
    stage_name: &std::ffi::OsStr,
    stage_fd: &std::fs::File,
    stage_path: &Path,
) -> RemoveFailure {
    if let Err(error) = remove_linux_delete_stage(parent_fd, stage_name, stage_fd, stage_path) {
        failure.possible_change = true;
        failure.notes.push(format!(
            "служебный каталог удаления остался по пути {} ({error})",
            stage_path.display()
        ));
    }
    failure
}

#[cfg(target_os = "linux")]
fn staged_delete_failure(path: &Path, staged_path: &Path, message: String) -> RemoveFailure {
    RemoveFailure {
        error: Box::new(FsError::Io {
            path: Some(path.to_path_buf()),
            message,
        }),
        possible_change: true,
        notes: vec![format!(
            "служебное место с непроверенным остатком: {}",
            staged_path.display()
        )],
    }
}

#[cfg(target_os = "linux")]
fn note_staged_leftover(mut failure: RemoveFailure, staged_path: &Path) -> RemoveFailure {
    failure.notes.push(format!(
        "остаток дерева оставлен в служебном месте: {}",
        staged_path.display()
    ));
    failure
}

#[cfg(target_os = "linux")]
fn tree_matches_after_move(
    before: &[Snapshot],
    original_root: &Path,
    moved_root: &Path,
    control: &dyn Control,
) -> Result<bool, FsError> {
    let after = tree_snapshot_with(moved_root, control, TREE_SNAPSHOT_LIMIT)?;
    if before.len() != after.len() {
        return Ok(false);
    }
    for (expected, seen) in before.iter().zip(&after) {
        let Ok(relative) = expected.path.strip_prefix(original_root) else {
            return Ok(false);
        };
        if seen.path != moved_root.join(relative) || !expected.same_element(seen) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Каталог не пуст: снимаем содержимое по закреплённым дескрипторам (`delete.rs`).
///
/// `parent_fd/name` указывает на карантинную запись; `path` остаётся только исходным display-путём.
/// Успех проверяется и по факту исчезновения исходного имени: если оно занято снова, это
/// `possibly_changed`, а не «удалено».
#[cfg(target_os = "linux")]
fn remove_tree_checked(
    parent_fd: &std::fs::File,
    name: &std::ffi::OsStr,
    path: &Path,
    shot: &Snapshot,
    control: &dyn Control,
) -> Result<RemovedItem, RemoveFailure> {
    use crate::delete::{self, Failure as TreeFailure};
    let counts = |removed: delete::Removed| {
        format!(
            "снято вложенных записей: файлов {}, каталогов {}, байт {}",
            removed.files, removed.dirs, removed.bytes
        )
    };
    let leftovers_note = |leftovers: &[PathBuf]| {
        let mut shown: Vec<String> = leftovers
            .iter()
            .take(8)
            .map(|one| one.display().to_string())
            .collect();
        if leftovers.len() > shown.len() {
            shown.push(format!("…и ещё {}", leftovers.len() - shown.len()));
        }
        format!("обход не завершён для исходных путей: {}", shown.join(", "))
    };
    match delete::remove_tree(parent_fd, name, path, control) {
        Ok(removed) => {
            if std::fs::symlink_metadata(path).is_ok() {
                return Err(RemoveFailure { error: Box::new(FsError::Io { path: Some(path.to_path_buf()),
                    message: "содержимое снято, но имя каталога всё ещё существует; проверьте путь вручную".to_string() }),
                    possible_change: true, notes: vec![counts(removed)] });
            }
            Ok(RemovedItem {
                shot: shot.clone(),
                nested: Nested {
                    files: removed.files,
                    dirs: removed.dirs,
                    bytes: removed.bytes,
                },
                notes: vec![counts(removed)],
            })
        }
        Err(TreeFailure::Partial {
            error,
            removed,
            leftovers,
        }) => Err(RemoveFailure {
            error,
            possible_change: true,
            notes: vec![format!(
                "{}. {}",
                counts(removed),
                leftovers_note(&leftovers)
            )],
        }),
        Err(TreeFailure::Canceled { removed, leftovers }) => Err(RemoveFailure {
            error: Box::new(FsError::Canceled),
            possible_change: true,
            notes: vec![format!(
                "{}. {}",
                counts(removed),
                leftovers_note(&leftovers)
            )],
        }),
    }
}

// Linux идёт своим путём (`remove_one_checked_linux_with`); эта версия нужна не-Linux и тестам,
// которые подменяют сам `remove_dir`, чтобы проверить отказ без настоящего удаления.
#[cfg(any(not(target_os = "linux"), test))]
fn remove_one_checked_with(
    path: &Path,
    expected: Option<&Confirmed>,
    mode: DeleteMode,
    control: &dyn Control,
    remove_dir: impl FnOnce(&Path) -> Result<(), RemoveFailure>,
) -> Result<RemovedItem, RemoveFailure> {
    let shot = snapshot(path)?;
    if let Some(expected) = expected {
        if !expected.shot.same_element(&shot) {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            }
            .into());
        }
        // Повторная сверка ранее снятого дерева: она не атомарна с удалением. Само удаление
        // не рекурсивно и отказывает для непустого каталога.
        if let Some(before) = &expected.tree {
            let now = tree_snapshot_with(path, control, TREE_SNAPSHOT_LIMIT)?;
            if &now != before {
                return Err(FsError::ElementChanged {
                    path: path.to_path_buf(),
                }
                .into());
            }
        }
    }
    match mode {
        // В trash 5.4 freedesktop перенос заменяет временную заглушку, а EXDEV копирует и
        // затем снимает исходник. Оба пути не связывают проверку имён с изменением диска.
        // До безопасного механизма не вызываем платформенную корзину и не удаляем окончательно.
        DeleteMode::Trash => return Err(trash_removal_unavailable().into()),
        DeleteMode::Permanent => {
            if shot.is_dir && !shot.is_symlink {
                remove_dir(path)?;
            } else {
                std::fs::remove_file(path)
                    .map_err(|error| RemoveFailure::uncertain(FsError::from_io(&error, path)))?;
            }
        }
    }
    Ok(RemovedItem::only(shot))
}

/// Непустые каталоги здесь не удаляются рекурсивно: снимок дерева не защищает новые вложения
/// после проверки. `remove_dir` атомарно отказывает, если каталог непуст на момент вызова.
/// Linux идёт своим путём — `delete::remove_tree` по закреплённым дескрипторам.
#[cfg(any(not(target_os = "linux"), test))]
fn remove_directory(path: &Path) -> Result<(), RemoveFailure> {
    remove_directory_with(path, |path| std::fs::remove_dir(path))
}

#[cfg(any(not(target_os = "linux"), test))]
fn remove_directory_with<F>(path: &Path, remove: F) -> Result<(), RemoveFailure>
where
    F: FnOnce(&Path) -> std::io::Result<()>,
{
    remove(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::DirectoryNotEmpty {
            return FsError::Io {
                path: Some(path.to_path_buf()),
                message: "непустой каталог: окончательное рекурсивное удаление временно отключено".to_string(),
            }.into();
        }
        RemoveFailure::uncertain(FsError::Io {
            path: Some(path.to_path_buf()),
            message: format!("удаление каталога не завершено ({error}); проверьте каталог, результат может быть неизвестен"),
        })
    })
}

// создание и переименование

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
/// На регистронезависимой ФС смена только регистра пока отказывает: путь через промежуточное
/// имя не защищён от конкурентной подмены.
pub fn rename_in_place(path: &Path, new_name: &str) -> Result<PathBuf, FsError> {
    rename_in_place_os(path, std::ffi::OsStr::new(new_name))
}

/// То же переименование, но имя приходит как `OsStr`: на Unix у имени могут быть байты вне
/// UTF-8, и приводить их к строке значило бы заменить их на `U+FFFD`. Читаемое имя
/// проверяется строковыми правилами, нечитаемое — байтовыми (`names::check_name_bytes`).
pub fn rename_in_place_os(path: &Path, new_name: &std::ffi::OsStr) -> Result<PathBuf, FsError> {
    rename_in_place_os_with_snapshot(path, new_name, None)
}

/// Переименование записи, виденной при показе формы. Снимок проверяется до вызова,
/// но не является атомарной проверкой личности при самом `rename`.
pub fn rename_in_place_os_checked(
    expected: &Snapshot,
    new_name: &std::ffi::OsStr,
) -> Result<PathBuf, FsError> {
    rename_in_place_os_with_snapshot(&expected.path, new_name, Some(expected))
}

fn rename_in_place_os_with_snapshot(
    path: &Path,
    new_name: &std::ffi::OsStr,
    expected: Option<&Snapshot>,
) -> Result<PathBuf, FsError> {
    let checked = match new_name.to_str() {
        Some(text) => names::check_name(text),
        None => names::check_name_bytes(&name_bytes(new_name)),
    };
    checked.map_err(|problem| FsError::BadName {
        name: new_name.to_string_lossy().into_owned(),
        problem,
    })?;
    let dir = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у элемента нет каталога".to_string(),
    })?;
    let target = dir.join(new_name);
    let shot = snapshot(path)?;
    if expected.is_some_and(|expected| !expected.same_element(&shot)) {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    if path == target {
        return Ok(target);
    }
    if let Some(note) = crate::busy::busy_note(path) {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: note,
        });
    }
    match std::fs::symlink_metadata(&target) {
        Ok(_) => return Err(FsError::AlreadyExists { path: target }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(FsError::from_io(&error, &target)),
    }
    // `rename` на Unix молча заменяет существующий файл: проверка «имя свободно» выше — не защита
    // от того, что имя заняли между проверкой и вызовом. Поэтому не заменяем вовсе.
    if !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    relocate_without_overwrite(path, &target, shot.is_dir)?;
    if !moved_matches(&shot, &target, None, &NeverControl) {
        return Err(uncertain_rename_error(path, &target, None));
    }
    Ok(target)
}

/// Переименование без замены: при недоступном атомарном способе — отказ.
/// Каталог нельзя неявно копировать: прямое переименование обязано сохранять метаданные.
fn relocate_without_overwrite(path: &Path, target: &Path, is_dir: bool) -> Result<(), FsError> {
    relocate_without_overwrite_with(path, target, is_dir, atomic_rename_no_replace(path, target))
}

fn relocate_without_overwrite_with(
    path: &Path,
    target: &Path,
    is_dir: bool,
    atomic: Option<std::io::Result<()>>,
) -> Result<(), FsError> {
    match rename_without_overwrite_with(path, target, is_dir, atomic) {
        Ok(RenameAttempt::Renamed) => return Ok(()),
        Ok(RenameAttempt::Occupied) => {
            return Err(FsError::AlreadyExists {
                path: target.to_path_buf(),
            });
        }
        Ok(RenameAttempt::NeedsCopy) => {}
        Err(error) => return Err(uncertain_rename_error(path, target, Some(&error))),
    }
    Err(FsError::Io {
        path: Some(target.to_path_buf()),
        message: "нельзя безопасно переименовать без замены на этой файловой системе".to_string(),
    })
}

/// Итог оценки объёма. `complete` — не украшение: «счёт неполон» бывает по двум причинам
/// (отменили; часть дерева не читается), и обе дают заниженное число. Показывать такое число
/// Как итог — значит обещать то, чего не посчитали.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measured {
    pub files: usize,
    pub bytes: u64,
    /// Всё, что было на пути, посчитано: не отменили и не упёрлись в отказ чтения.
    pub complete: bool,
    /// Обход остановили отменой (а не отказом чтения): это разные ответы, и путать их нельзя —
    /// отмену не переспрашивают, а на нечитаемое дерево можно продолжать с оговоркой.
    pub cancelled: bool,
}

/// Оговорка к счёту, который неполон не по вине человека: часть дерева не читается.
/// Слово одно на всех, кто его произносит, — чтобы «неполон» нельзя было потерять по дороге.
pub const MEASURE_INCOMPLETE_NOTE: &str = "счёт размера неполон: часть дерева не читается";

/// Сколько файлов и байт предстоит перенести: оценка объёма для прогресса.
///
/// Считается до старта и в том же потоке, что операция: обходить дерево в потоке интерфейса
/// нельзя (I24). Символические ссылки не разворачиваются — копируем ссылку, а не её цель.
///
/// `control` читается на каждом шаге: обход большого дерева — это работа, которую человек
/// Вправе остановить. Отмена не ошибка: в `Measured` остаётся то, что успели
/// посчитать, а `complete = false` говорит, что это не итог.
pub fn measure_with(paths: &[PathBuf], control: &dyn Control) -> Measured {
    struct Walk<'a> {
        control: &'a dyn Control,
        cancelled: bool,
        unreadable: bool,
    }
    impl Walk<'_> {
        fn walk(&mut self, path: &Path, files: &mut usize, bytes: &mut u64, depth: usize) {
            if self.cancelled || self.control.is_cancelled() {
                self.cancelled = true;
                return;
            }
            if depth > MAX_WALK_DEPTH {
                // Глубже не идём (стек), но неполноту называем флагом:
                // `complete` не должен обещать посчитанное дерево.
                self.unreadable = true;
                return;
            }
            let Ok(metadata) = std::fs::symlink_metadata(path) else {
                // Исчезнувший файл — норма (его могли убрать между выбором и счётом),
                // а вот отказ на каталоге значит, что внутри осталось несчитанное.
                return;
            };
            if metadata.is_dir() {
                let Ok(reader) = std::fs::read_dir(path) else {
                    self.unreadable = true;
                    return;
                };
                for child in reader {
                    // Ошибка отдельной записи — дерево посчитано не полностью:
                    // тот же отказ, что и непрочитанный каталог целиком.
                    match child {
                        Ok(child) => self.walk(&child.path(), files, bytes, depth + 1),
                        Err(_) => self.unreadable = true,
                    }
                }
                return;
            }
            *files += 1;
            *bytes += metadata.len();
            // Обход — работа: счётчик размера каталога и оценка перед операцией
            // обязаны двигать те же числа, что и сама операция.
            self.control.add_file();
            self.control.add_bytes(metadata.len());
        }
    }

    let mut walk = Walk {
        control,
        cancelled: false,
        unreadable: false,
    };
    let mut files = 0;
    let mut bytes = 0;
    for path in paths {
        walk.walk(path, &mut files, &mut bytes, 0);
    }
    Measured {
        files,
        bytes,
        complete: !walk.cancelled && !walk.unreadable,
        cancelled: walk.cancelled,
    }
}

/// Оценка объёма без отмены: тот же обход с пустым `Control`. Для мест, где счёт короткий
/// и останавливать его нечем (свойства, тесты), — чтобы не плодить заглушки в каждом вызове.
pub fn measure(paths: &[PathBuf]) -> (usize, u64) {
    /// Некуда докладывать: отмены нет, прогресса нет.
    struct Unstoppable;
    impl Control for Unstoppable {
        fn is_cancelled(&self) -> bool {
            false
        }
    }
    let measured = measure_with(paths, &Unstoppable);
    (measured.files, measured.bytes)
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

    #[test]
    fn bounded_text_reader_accepts_limit_and_refuses_one_more_byte() {
        let dir = temp_dir("bounded-text");
        let path = dir.join("input.txt");
        std::fs::write(&path, b"abcd").expect("точный предел");
        assert_eq!(read_regular_text_bounded(&path, 4).unwrap(), "abcd");

        std::fs::write(&path, b"abcde").expect("предел плюс один");
        let error = read_regular_text_bounded(&path, 4).unwrap_err();
        assert!(
            error.to_string().contains("предел чтения 4 байт"),
            "{error}"
        );
        assert_eq!(error.code(), "io");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mtime_of(path: &Path) -> std::time::SystemTime {
        std::fs::metadata(path)
            .expect("метаданные")
            .modified()
            .expect("время изменения")
    }

    fn set_mtime_of(path: &Path, when: std::time::SystemTime) {
        crate::attributes::apply_patch(
            path,
            &crate::attributes::AttributePatch {
                times: Some(crate::attributes::TimePatch {
                    modified: Some(when),
                }),
                ..Default::default()
            },
        )
        .expect("установить время изменения");
    }

    /// Копирование сохраняет время изменения источника у файла и каталога —
    /// без этого быстрое сравнение после своей же копии видит всё изменённым.
    #[test]
    fn copy_preserves_modified_times_of_file_and_directory() {
        let dir = temp_dir("preserve-modified");
        let src = dir.join("src");
        let dst = dir.join("dst");
        std::fs::create_dir_all(src.join("sub")).expect("дерево источника");
        std::fs::create_dir_all(&dst).expect("назначение");
        std::fs::write(src.join("sub/file.txt"), b"data").expect("файл");
        let epoch = std::time::UNIX_EPOCH;
        let file_when = epoch + std::time::Duration::from_secs(1_600_000_000);
        let sub_when = epoch + std::time::Duration::from_secs(1_600_000_100);
        let root_when = epoch + std::time::Duration::from_secs(1_600_000_200);
        set_mtime_of(&src.join("sub/file.txt"), file_when);
        set_mtime_of(&src.join("sub"), sub_when);
        set_mtime_of(&src, root_when);

        let report = copy(&[src.clone()], &dst, ConflictPolicy::Ask, &CancelToken::new())
            .expect("копия");
        assert!(report.error.is_none(), "копия без ошибок: {:?}", report.error);
        assert_eq!(mtime_of(&dst.join("src/sub/file.txt")), file_when);
        assert_eq!(mtime_of(&dst.join("src/sub")), sub_when);
        assert_eq!(mtime_of(&dst.join("src")), root_when);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Пары копируют вложенные файлы по явным назначениям, а назначение,
    /// разошедшееся с моментом сравнения, останавливает работу до записи.
    #[test]
    fn copy_pairs_copies_nested_paths_and_guards_the_compared_state() {
        let dir = temp_dir("copy-pairs");
        let src = dir.join("src");
        let dst = dir.join("dst");
        std::fs::create_dir_all(src.join("root/sub")).expect("источник");
        std::fs::create_dir_all(dst.join("root/sub")).expect("назначение");
        std::fs::write(src.join("root/a.txt"), b"new").expect("новый файл");
        std::fs::write(src.join("root/sub/b.txt"), b"newer").expect("изменённый файл");
        std::fs::write(dst.join("root/sub/b.txt"), b"old").expect("старое назначение");
        let expect = |path: &Path| {
            let meta = std::fs::metadata(path).expect("метаданные назначения");
            PairExpect {
                size: Some(meta.len()),
                modified_ms: meta
                    .modified()
                    .ok()
                    .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64),
                id: Some(snapshot_from_metadata(path, &meta).id),
            }
        };
        let pairs = vec![
            CopyPair {
                source: src.join("root/a.txt"),
                target: dst.join("root/a.txt"),
                expected: None,
            },
            CopyPair {
                source: src.join("root/sub/b.txt"),
                target: dst.join("root/sub/b.txt"),
                expected: Some(expect(&dst.join("root/sub/b.txt"))),
            },
        ];
        let report = copy_pairs(&pairs, &CancelToken::new(), VerifyMode::Off).expect("пары");
        assert!(report.error.is_none(), "пары без ошибок: {:?}", report.error);
        assert_eq!(std::fs::read(dst.join("root/a.txt")).expect("новая копия"), b"new");
        assert_eq!(
            std::fs::read(dst.join("root/sub/b.txt")).expect("изменённая копия"),
            b"newer"
        );

        // Назначение изменилось после сравнения — отказ, а не перезапись.
        std::fs::write(dst.join("root/sub/b.txt"), b"tampered-longer").expect("подмена");
        let again = copy_pairs(&pairs[1..], &CancelToken::new(), VerifyMode::Off);
        assert!(again.is_err(), "изменившееся назначение останавливает работу");
        assert_eq!(
            std::fs::read(dst.join("root/sub/b.txt")).expect("подмена цела"),
            b"tampered-longer"
        );

        // Подмена с теми же размером и временем отличается идентификатором.
        let target = dst.join("root/sub/b.txt");
        let saved = dst.join("root/sub/saved.txt");
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::write(&target, b"old").expect("цель");
        set_mtime_of(&target, when);
        let guarded = CopyPair {
            source: src.join("root/sub/b.txt"),
            target: target.clone(),
            expected: Some(expect(&target)),
        };
        std::fs::rename(&target, &saved).expect("сохранили оригинал");
        std::fs::write(&target, b"alt").expect("подмена");
        set_mtime_of(&target, when);
        assert!(copy_pairs(&[guarded], &CancelToken::new(), VerifyMode::Off).is_err());
        assert_eq!(std::fs::read(&target).expect("подмена цела"), b"alt");
        assert_eq!(std::fs::read(&saved).expect("оригинал цел"), b"old");

        // Новое назначение появилось после сравнения — тоже отказ.
        let appeared = CopyPair {
            source: src.join("root/a.txt"),
            target: dst.join("root/sub/b.txt"),
            expected: None,
        };
        assert!(
            copy_pairs(
                std::slice::from_ref(&appeared),
                &CancelToken::new(),
                VerifyMode::Off
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pair_without_destination_identity_must_not_overwrite() {
        let dir = temp_dir("copy-pair-no-identity");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"new").expect("источник");
        std::fs::write(&target, b"old").expect("назначение");
        let meta = std::fs::symlink_metadata(&target).expect("метаданные");
        let weak_ids = [
            None,
            Some(FileId::Path(target.clone())),
            Some(FileId::Fallback {
                created: meta.created().ok(),
                size: meta.len(),
                modified: meta.modified().ok(),
            }),
        ];
        for id in weak_ids {
            let pair = CopyPair {
                source: source.clone(),
                target: target.clone(),
                expected: Some(PairExpect {
                    size: Some(meta.len()),
                    modified_ms: meta
                        .modified()
                        .ok()
                        .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|time| time.as_millis() as u64),
                    id,
                }),
            };
            assert!(copy_pairs(&[pair], &CancelToken::new(), VerifyMode::Off).is_err());
            assert_eq!(std::fs::read(&target).expect("назначение цело"), b"old");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn a_pair_does_not_replace_a_target_swapped_while_copying() {
        struct Swap {
            target: PathBuf,
            saved: PathBuf,
            when: std::time::SystemTime,
            done: AtomicBool,
        }
        impl Control for Swap {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn start_file(&self, _: &Path, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&self.target, &self.saved).expect("прежнее назначение");
                    std::fs::write(&self.target, b"alt").expect("подмена");
                    set_mtime_of(&self.target, self.when);
                }
            }
        }
        let dir = temp_dir("copy-pair-swap");
        let source = dir.join("source");
        let target = dir.join("target");
        let saved = dir.join("saved");
        std::fs::write(&source, b"new").expect("источник");
        std::fs::write(&target, b"old").expect("назначение");
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        set_mtime_of(&target, when);
        let shot = snapshot(&target).expect("снимок");
        let pair = CopyPair {
            source,
            target: target.clone(),
            expected: Some(PairExpect {
                size: Some(shot.size),
                modified_ms: Some(
                    when.duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as u64,
                ),
                id: Some(shot.id),
            }),
        };
        let control = Swap {
            target: target.clone(),
            saved: saved.clone(),
            when,
            done: AtomicBool::new(false),
        };
        let result = copy_pairs(&[pair], &control, VerifyMode::Off);
        assert!(control.done.load(Ordering::SeqCst));
        assert!(
            !result.as_ref().is_ok_and(|report| report.error.is_none()),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&target).expect("подмена цела"), b"alt");
        assert_eq!(std::fs::read(&saved).expect("прежнее цело"), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[cfg(unix)]
    #[test]
    fn bounded_text_reader_refuses_links_and_fifos_before_reading() {
        let dir = temp_dir("bounded-special");
        let regular = dir.join("regular");
        let link = dir.join("link");
        let fifo = dir.join("fifo");
        std::fs::write(&regular, b"ok").expect("файл");
        std::os::unix::fs::symlink(&regular, &link).expect("ссылка");
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .expect("fifo");
        assert!(matches!(
            read_regular_text_bounded(&link, 8),
            Err(FsError::SpecialFile { .. })
        ));
        assert!(matches!(
            read_regular_text_bounded(&fifo, 8),
            Err(FsError::SpecialFile { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Каталог на тест: уникален и не пересекается с интеграционными тестами.
    /// чей корень копии — решает `create_dir`, а не прежняя сверка «имени не было».
    #[test]
    fn the_root_belongs_to_whoever_created_it() {
        let dir = temp_dir("root-claim");
        let target = dir.join("tree");
        assert_eq!(claim_root(&target).expect("создание"), RootClaim::Ours);
        assert!(target.is_dir());
        assert_eq!(
            claim_root(&target).expect("второй раз"),
            RootClaim::Foreign,
            "имя уже занято — корень не наш"
        );
        let file = dir.join("note.txt");
        std::fs::write(&file, b"x").expect("файл");
        assert_eq!(
            claim_root(&file).expect("имя занято файлом"),
            RootClaim::Foreign
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tn-ops-unit-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    #[cfg(windows)]
    #[test]
    fn confirmed_copy_and_move_refuse_a_busy_file_before_any_effect() {
        use std::os::windows::fs::OpenOptionsExt as _;

        let dir = temp_dir("confirmed-busy");
        let source = dir.join("source.txt");
        let destination = dir.join("destination");
        std::fs::write(&source, b"source remains").expect("источник");
        std::fs::create_dir_all(&destination).expect("назначение");
        let confirmed = confirm(&source).expect("подтверждённый элемент");
        // Нулевой share mode удерживает файл открытым так, как чужой процесс на Windows.
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&source)
            .expect("заблокировать источник");

        let copied = copy_confirmed(
            std::slice::from_ref(&confirmed),
            &destination,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            None,
        );
        assert!(
            matches!(&copied, Err(FsError::Io { message, .. }) if message.contains(crate::busy::BUSY_NOTE)),
            "подтверждённая копия обязана отказать на занятом файле: {copied:?}"
        );
        assert!(!destination.join("source.txt").exists());

        let moved = move_confirmed(
            std::slice::from_ref(&confirmed),
            &destination,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
        );
        assert!(
            matches!(&moved, Err(FsError::Io { message, .. }) if message.contains(crate::busy::BUSY_NOTE)),
            "подтверждённый перенос обязан отказать на занятом файле: {moved:?}"
        );
        assert!(source.exists(), "источник сохранён");
        assert!(!destination.join("source.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_created_root_is_not_lost_if_the_source_disappears_before_counting() {
        struct RemoveSourceAfterRoot {
            source: PathBuf,
            target: PathBuf,
            done: AtomicBool,
        }
        impl Control for RemoveSourceAfterRoot {
            fn is_cancelled(&self) -> bool {
                if self.target.exists() && !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::remove_dir(&self.source).unwrap();
                }
                false
            }
        }
        for confirmed in [false, true] {
            let dir = temp_dir("created-root-before-count");
            let source = dir.join("source");
            let dest = dir.join("destination");
            std::fs::create_dir(&source).unwrap();
            std::fs::create_dir(&dest).unwrap();
            let target = dest.join("source");
            let control = RemoveSourceAfterRoot {
                source: source.clone(),
                target: target.clone(),
                done: AtomicBool::new(false),
            };
            let report = if confirmed {
                let chosen = confirm(&source).unwrap();
                copy_confirmed(&[chosen], &dest, ConflictPolicy::Ask, &control, None)
            } else {
                copy(&[source], &dest, ConflictPolicy::Ask, &control)
            }
            .expect("созданный каталог и ошибка должны вернуться отчётом");
            assert_eq!(report.items(), 0);
            assert_eq!(report.state(), OpState::Partial);
            assert!(report.error.is_some());
            assert_eq!(report.created, vec![target.clone()]);
            assert!(target.is_dir());
            assert!(
                report
                    .summary()
                    .unwrap()
                    .contains(&target.display().to_string())
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn copy_source_substitution_does_not_open_a_symlink_fifo_or_other_file() {
        use std::os::unix::fs::symlink;
        for replacement in ["symlink", "symlink-original", "fifo", "file"] {
            let dir = temp_dir("copy-source-swap");
            let source = dir.join("source");
            let foreign = dir.join("foreign");
            std::fs::write(&source, b"ours").unwrap();
            std::fs::write(&foreign, b"foreign").unwrap();
            let result = open_regular_for_copy_with(&source, || {
                std::fs::rename(&source, dir.join("original")).unwrap();
                match replacement {
                    "symlink" => symlink(&foreign, &source).unwrap(),
                    "symlink-original" => symlink(dir.join("original"), &source).unwrap(),
                    "fifo" => rustix::fs::mkfifoat(
                        rustix::fs::CWD,
                        &source,
                        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                    )
                    .unwrap(),
                    _ => std::fs::write(&source, b"evil").unwrap(),
                }
            });
            assert!(
                matches!(result, Err(FsError::ElementChanged { .. })),
                "{replacement}: {result:?}"
            );
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
            assert_eq!(std::fs::read(dir.join("original")).unwrap(), b"ours");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn journal_append_refuses_special_files_and_does_not_create_when_forbidden() {
        use std::os::unix::fs::FileTypeExt;
        let dir = temp_dir("append-special");
        let path = dir.join("journal");
        assert!(open_regular_nofollow_append(&path, false).is_err());
        assert!(!path.exists());
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &path,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .unwrap();
        assert!(open_regular_nofollow_append(&path, true).is_err());
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_fifo()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn append_snapshot_rejects_symlink_or_fifo_substitution_before_open() {
        use rustix::fs::OFlags;
        use std::os::unix::fs::symlink;
        for replacement in ["symlink", "fifo", "file"] {
            let dir = temp_dir("append-open-swap");
            let path = dir.join("journal");
            let foreign = dir.join("foreign");
            std::fs::write(&path, b"original").unwrap();
            std::fs::write(&foreign, b"foreign").unwrap();
            let shot = snapshot(&path).unwrap();
            let opened = open_regular_snapshot_access(
                &shot,
                &path,
                || {
                    std::fs::rename(&path, dir.join("saved")).unwrap();
                    match replacement {
                        "symlink" => symlink(&foreign, &path).unwrap(),
                        "fifo" => rustix::fs::mkfifoat(
                            rustix::fs::CWD,
                            &path,
                            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                        )
                        .unwrap(),
                        _ => std::fs::write(&path, b"replacement").unwrap(),
                    }
                },
                OFlags::RDWR | OFlags::APPEND,
            );
            assert!(
                matches!(opened, Err(FsError::ElementChanged { .. })),
                "{replacement}: {opened:?}"
            );
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
            assert_eq!(std::fs::read(dir.join("saved")).unwrap(), b"original");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn copy_source_symlink_can_be_read_but_keeps_the_selected_file_open() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("copy-source-link");
        let source = dir.join("source");
        let link = dir.join("link");
        std::fs::write(&source, b"original").unwrap();
        symlink(&source, &link).unwrap();
        let mut file = open_regular_for_copy(&link).unwrap();
        std::fs::rename(&source, dir.join("moved")).unwrap();
        std::fs::write(&source, b"other").unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"original");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn directory_copy_never_chmods_a_substituted_root_or_child() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        struct Swap {
            path: PathBuf,
            moved: PathBuf,
            foreign: PathBuf,
            done: AtomicBool,
        }
        impl Control for Swap {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_file(&self) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&self.path, &self.moved).unwrap();
                    symlink(&self.foreign, &self.path).unwrap();
                }
            }
        }
        for nested in [false, true] {
            let dir = temp_dir("directory-chmod-swap");
            let source = dir.join("source");
            let dest = dir.join("destination");
            let foreign = dir.join("foreign");
            std::fs::create_dir_all(source.join("inner")).unwrap();
            std::fs::create_dir(&dest).unwrap();
            std::fs::create_dir(&foreign).unwrap();
            std::fs::write(source.join("inner/file"), b"ours").unwrap();
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(source.join("inner"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o700)).unwrap();
            let target = dest.join("source");
            let swapped = if nested {
                target.join("inner")
            } else {
                target.clone()
            };
            let control = Swap {
                path: swapped.clone(),
                moved: dir.join("saved-dir"),
                foreign: foreign.clone(),
                done: AtomicBool::new(false),
            };
            let result = copy(&[source.clone()], &dest, ConflictPolicy::Ask, &control).unwrap();
            assert!(result.error.is_some(), "подмену нужно назвать: {result:?}");
            assert_eq!(
                std::fs::metadata(&foreign).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert!(
                std::fs::symlink_metadata(&swapped)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read(source.join("inner/file")).unwrap(), b"ours");
            assert!(
                result
                    .notes
                    .iter()
                    .any(|note| note.contains("права нового каталога"))
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn move_verification_rejects_an_identical_copy_replaced_while_being_read() {
        use std::sync::atomic::AtomicUsize;
        struct Replace {
            path: PathBuf,
            calls: AtomicUsize,
        }
        impl Control for Replace {
            fn is_cancelled(&self) -> bool {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    std::fs::rename(&self.path, self.path.with_extension("old-copy")).unwrap();
                    std::fs::write(&self.path, b"same bytes").unwrap();
                }
                false
            }
        }
        let dir = temp_dir("move-copy-substitution");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"same bytes").unwrap();
        std::fs::write(&target, b"same bytes").unwrap();
        let shot = snapshot(&source).unwrap();
        let control = Replace {
            path: target.clone(),
            calls: AtomicUsize::new(0),
        };
        let result = verify_move_copy(&source, &target, &shot, None, &control);
        assert!(
            result.is_err(),
            "совпадающие байты другой записи — не та же копия"
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"same bytes");
        assert_eq!(
            std::fs::read(target.with_extension("old-copy")).unwrap(),
            b"same bytes"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlink_at_nested_destination_is_never_used_as_a_directory() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("directory-link-existing");
        let source = dir.join("source");
        let foreign = dir.join("foreign");
        let target = dir.join("target");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(source.join("child"), b"ours").unwrap();
        symlink(&foreign, &target).unwrap();
        let mut report = OpReport::default();
        let result = copy_tree(
            &source,
            &target,
            &CancelToken::new(),
            &mut report,
            true,
            None,
            VerifyMode::Off,
            0,
        );
        assert!(matches!(result, Err(FsError::ElementChanged { .. })));
        assert!(!foreign.join("child").exists());
        assert_eq!(std::fs::read(source.join("child")).unwrap(), b"ours");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn copied_file_permissions_come_from_the_open_input_not_a_substituted_path() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        struct Swap {
            source: PathBuf,
            foreign: PathBuf,
            done: AtomicBool,
        }
        impl Control for Swap {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&self.source, self.source.with_extension("original")).unwrap();
                    symlink(&self.foreign, &self.source).unwrap();
                }
            }
        }
        let dir = temp_dir("file-permission-source-swap");
        let source = dir.join("source");
        let foreign = dir.join("foreign");
        std::fs::write(&source, b"private").unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o644)).unwrap();
        let control = Swap {
            source: source.clone(),
            foreign: foreign.clone(),
            done: AtomicBool::new(false),
        };
        let mut report = OpReport::default();
        let (part, complete) = write_part(
            &source,
            dir.join("part"),
            &control,
            &mut report,
            VerifyMode::Off,
        )
        .unwrap();
        assert!(complete);
        assert_eq!(std::fs::read(&part).unwrap(), b"private");
        assert_eq!(
            std::fs::metadata(&part).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&foreign).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn copied_directories_are_private_and_report_that_permissions_were_not_copied() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("private-copy-dirs");
        let source = dir.join("source");
        let dest = dir.join("destination");
        std::fs::create_dir_all(source.join("inner")).unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(source.join("inner/file"), b"payload").unwrap();
        let result = copy(&[source], &dest, ConflictPolicy::Ask, &CancelToken::new()).unwrap();
        assert!(result.error.is_none(), "{result:?}");
        for path in [dest.join("source"), dest.join("source/inner")] {
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0
            );
            assert!(
                result
                    .notes
                    .iter()
                    .any(|note| note.contains(&path.display().to_string()))
            );
        }
        let _ = std::fs::remove_dir_all(dir);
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

    #[cfg(unix)]
    #[test]
    fn substituted_copy_part_is_not_published_even_without_verification() {
        use std::os::unix::fs::symlink;
        struct SwapPart {
            dir: PathBuf,
            foreign: PathBuf,
            saved: PathBuf,
            done: AtomicBool,
        }
        impl Control for SwapPart {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    let part = std::fs::read_dir(&self.dir)
                        .unwrap()
                        .map(|entry| entry.unwrap().path())
                        .find(|path| {
                            path.file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with(".tn-part-")
                        })
                        .unwrap();
                    std::fs::rename(&part, &self.saved).unwrap();
                    symlink(&self.foreign, &part).unwrap();
                }
            }
        }
        for mode in [VerifyMode::Off, VerifyMode::SizeSha256] {
            let dir = temp_dir("substituted-copy-part");
            let source = dir.join("source");
            let destination = dir.join("dest");
            let foreign = dir.join("foreign");
            let saved = dir.join("saved");
            std::fs::create_dir(&destination).unwrap();
            std::fs::write(&source, b"ours").unwrap();
            std::fs::write(&foreign, b"foreign").unwrap();
            let control = SwapPart {
                dir: destination.clone(),
                foreign: foreign.clone(),
                saved: saved.clone(),
                done: AtomicBool::new(false),
            };
            let report = copy_with(
                &[source.clone()],
                &destination,
                ConflictPolicy::Ask,
                &control,
                mode,
            )
            .unwrap();
            assert!(matches!(report.error, Some(FsError::ElementChanged { .. })));
            assert_eq!(report.parts_left.len(), 1);
            assert!(!destination.join("source").exists());
            assert!(
                std::fs::symlink_metadata(&report.parts_left[0])
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
            assert_eq!(std::fs::read(&saved).unwrap(), b"ours");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn substituted_destination_before_reservation_is_not_called_a_success() {
        let dir = temp_dir("reserve-target-swap");
        let target = dir.join("target");
        let part = dir.join("part");
        let original = dir.join("saved-original");
        std::fs::write(&target, b"same bytes").unwrap();
        std::fs::write(&part, b"new").unwrap();
        let mut reserved = None;
        let error = publish_with_hooks(
            &part,
            &target,
            |backup| {
                std::fs::rename(&target, &original).unwrap();
                std::fs::write(&target, b"same bytes").unwrap();
                reserved = Some(backup.to_path_buf());
            },
            |_| {},
        )
        .unwrap_err();
        let backup = reserved.unwrap();
        assert!(error.wire().contains(&backup.display().to_string()));
        assert!(!target.exists());
        assert_eq!(std::fs::read(&original).unwrap(), b"same bytes");
        assert_eq!(std::fs::read(&backup).unwrap(), b"same bytes");
        assert_eq!(std::fs::read(&part).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_during_verification_names_the_unpublished_part() {
        // После единственного блока разрешаем проверку конца источника, затем отменяем уже
        // внутри повторного чтения части. Так тест не путает отмену записи с отменой проверки.
        struct CancelOnVerify(AtomicU32);
        impl Control for CancelOnVerify {
            fn is_cancelled(&self) -> bool {
                if self.0.load(Ordering::SeqCst) == 0 {
                    return false;
                }
                self.0.fetch_add(1, Ordering::SeqCst) >= 2
            }
            fn add_bytes(&self, _: u64) {
                self.0.store(1, Ordering::SeqCst);
            }
            // Замер перед копированием тоже репортит байты: без этого пульта
            // счётчик отмены уехал бы ещё на замере.
            fn add_file(&self) {
                self.0.store(1, Ordering::SeqCst);
            }
        }

        let dir = temp_dir("cancel-verification");
        let source = dir.join("source.txt");
        let destination = dir.join("destination");
        std::fs::create_dir(&destination).expect("каталог назначения");
        std::fs::write(&source, b"original").expect("источник");
        let control = CancelOnVerify(AtomicU32::new(0));
        let report = copy_with(
            std::slice::from_ref(&source),
            &destination,
            ConflictPolicy::Ask,
            &control,
            VerifyMode::SizeSha256,
        )
        .expect("отмена с отчётом, не голая ошибка");

        assert!(report.canceled, "отмена названа");
        assert_eq!(report.parts_left.len(), 1, "остаток назван: {report:?}");
        assert_eq!(
            std::fs::read(&report.parts_left[0]).expect("часть"),
            b"original"
        );
        assert!(
            !destination.join("source.txt").exists(),
            "копия не опубликована"
        );
        assert_eq!(std::fs::read(&source).expect("источник"), b"original");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn missing_source_after_reading_is_not_silently_called_unchanged() {
        struct RemoveSource {
            path: PathBuf,
            done: std::sync::atomic::AtomicBool,
        }
        impl Control for RemoveSource {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::remove_file(&self.path).expect("источник исчезает во время чтения");
                }
            }
        }
        let dir = temp_dir("source-vanished-during-verify");
        let source = dir.join("source.txt");
        let destination = dir.join("destination");
        std::fs::create_dir(&destination).expect("каталог назначения");
        std::fs::write(&source, b"original").expect("источник");
        let control = RemoveSource {
            path: source.clone(),
            done: std::sync::atomic::AtomicBool::new(false),
        };
        let report = copy_with(
            std::slice::from_ref(&source),
            &destination,
            ConflictPolicy::Ask,
            &control,
            VerifyMode::SizeSha256,
        )
        .expect("отчёт копии");
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("изменяемого файла")),
            "{report:?}"
        );
        assert_eq!(
            std::fs::read(destination.join("source.txt")).expect("копия"),
            b"original"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_part_stops_on_the_next_block_and_keeps_the_partial_name() {
        let dir = temp_dir("blocks");
        let source = dir.join("big.bin");
        std::fs::write(&source, vec![7u8; 1024 * 1024]).expect("источник");
        let part = dir.join(".tn-part-1-1");

        // Разрешаем два блока, отменяем перед третьим — детерминированно.
        let probe = Probe::stopping_after(2);
        let (part, finished) = write_part(
            &source,
            part,
            &probe,
            &mut OpReport::default(),
            VerifyMode::Off,
        )
        .expect("запись без ошибок");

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
        let (part, finished) = write_part(
            &source,
            part,
            &probe,
            &mut OpReport::default(),
            VerifyMode::Off,
        )
        .expect("запись без ошибок");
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
        let (part, finished) = write_part(
            &source,
            part,
            &probe,
            &mut OpReport::default(),
            VerifyMode::Off,
        )
        .expect("запись без ошибок");
        assert!(!finished);
        let on_disk = std::fs::metadata(&part).expect("метаданные").len();
        assert_eq!(on_disk, 2 * 256 * 1024);
        assert_eq!(probe.bytes(), on_disk, "счётчик байт не врёт");

        // Полная копия: счётчик равен размеру, файл посчитан один раз.
        let whole = dir.join(".tn-part-9-2");
        let probe = Probe::default();
        assert!(
            write_part(
                &source,
                whole,
                &probe,
                &mut OpReport::default(),
                VerifyMode::Off
            )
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
    fn measure_reports_each_counted_file_and_byte_to_the_control() {
        let dir = temp_dir("measure-report");
        std::fs::write(dir.join("a.bin"), vec![0u8; 100]).expect("файл");
        std::fs::create_dir_all(dir.join("sub")).expect("каталог");
        std::fs::write(dir.join("sub/b.bin"), vec![0u8; 250]).expect("файл");

        let probe = Probe::default();
        let measured = measure_with(std::slice::from_ref(&dir), &probe);
        assert_eq!((measured.files, measured.bytes), (2, 350));
        assert_eq!(
            probe.files.load(Ordering::SeqCst),
            2,
            "каждый посчитанный файл доложен пульту"
        );
        assert_eq!(probe.bytes(), 350, "каждый посчитанный байт доложен пульту");
    }

    // Глубокое дерево фабрикуется только там, где путь в тысячу с лишним
    // символов не упрётся в лимит длины пути ОС.
    #[cfg(unix)]
    #[test]
    fn measure_of_a_tree_deeper_than_the_walk_limit_says_incomplete() {
        let dir = temp_dir("measure-deep");
        let mut deep = dir.clone();
        for _ in 0..MAX_WALK_DEPTH + 8 {
            deep.push("a");
            std::fs::create_dir(&deep).expect("каталог");
        }
        std::fs::write(deep.join("leaf.bin"), b"x").expect("файл");

        let measured = measure_with(std::slice::from_ref(&dir), &Probe::default());
        assert!(
            !measured.complete,
            "дерево глубже предела не посчитано до конца — счёт неполон: {measured:?}"
        );
        assert_eq!(measured.files, 0, "лист за пределом не посчитан: {measured:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_refuses_a_tree_deeper_than_the_walk_limit() {
        let dir = temp_dir("copy-deep");
        let source = dir.join("source");
        std::fs::create_dir(&source).unwrap();
        let mut deep = source.clone();
        for _ in 0..MAX_WALK_DEPTH + 8 {
            deep.push("a");
            std::fs::create_dir(&deep).unwrap();
        }
        std::fs::write(deep.join("leaf.bin"), b"x").unwrap();

        let mut report = OpReport::default();
        let result = copy_tree(
            &source,
            &dir.join("target"),
            &CancelToken::new(),
            &mut report,
            false,
            None,
            VerifyMode::Off,
            0,
        );
        assert!(
            matches!(result, Err(FsError::Io { .. })),
            "глубже предела — честный отказ, не стек: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_count_says_it_is_incomplete_instead_of_pretending_to_be_a_total() {
        let dir = temp_dir("measure-cancel");
        std::fs::create_dir_all(dir.join("sub")).expect("каталог");
        std::fs::write(dir.join("a.bin"), vec![0u8; 100]).expect("файл");
        std::fs::write(dir.join("sub/b.bin"), vec![0u8; 250]).expect("файл");

        // Считаем без отмены: всё прочитано, число — итог.
        let clean = measure_with(std::slice::from_ref(&dir), &CancelToken::default());
        assert_eq!((clean.files, clean.bytes), (2, 350));
        assert!(clean.complete, "без отмены счёт полон");
        assert!(!clean.cancelled, "и отменённым не считается");

        // Считаем с уже нажатой отменой: обход не начинается, но число не выдаётся
        // За итог — `complete = false` и `cancelled = true`.
        let token = CancelToken::default();
        token.cancel();
        let stopped = measure_with(std::slice::from_ref(&dir), &token);
        assert_eq!(stopped.files, 0);
        assert!(!stopped.complete, "отменённый счёт не выдаётся за итог");
        assert!(
            stopped.cancelled,
            "причина названа: это отмена, а не отказ чтения"
        );
    }

    #[test]
    fn copy_counts_files_for_the_queue_but_not_for_the_report_only() {
        let dir = temp_dir("files");
        let source = dir.join("a.bin");
        std::fs::write(&source, vec![1u8; 4096]).expect("источник");
        let destination = dir.join("out");
        std::fs::create_dir_all(&destination).expect("назначение");

        let probe = Probe::default();
        let report = copy(
            std::slice::from_ref(&source),
            &destination,
            ConflictPolicy::Ask,
            &probe,
        )
        .expect("копия без ошибок");
        assert_eq!(report.files, 1);
        assert_eq!(
            probe.files.load(Ordering::SeqCst),
            1,
            "файл посчитан и в пульте"
        );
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
        let finished = copy_file(
            &source,
            &target,
            &cancel,
            &mut report,
            false,
            None,
            VerifyMode::Off,
        )
        .expect("без ошибок");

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

    /// При отказе link не пытаемся занять имя и переименовать поверх резерва: чужое
    /// имя могло бы появиться в незащищённом окне. Готовая часть остаётся для человека.
    #[test]
    fn unavailable_hard_link_refuses_without_touching_target_or_part() {
        let dir = temp_dir("link-unavailable");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").expect("временное имя");
        let result = publish_without_overwrite_with(&part, &target, |_, target| {
            std::fs::write(target, b"foreign").expect("чужой файл");
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "no hard links",
            ))
        });
        assert!(
            matches!(&result, Err(FsError::Io { message, .. }) if message.contains(&part.display().to_string())),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&target).expect("чужой файл"), b"foreign");
        assert_eq!(std::fs::read(&part).expect("готовая часть"), b"payload");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_and_viewer_save_as_report_successful_link_publication() {
        let dir = temp_dir("link-success-report");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"payload").unwrap();
        let mut report = OpReport::default();
        assert!(
            copy_file_with_publisher(
                &source,
                &target,
                &CancelToken::new(),
                &mut report,
                false,
                None,
                VerifyMode::Off,
                |part, target| publish_without_overwrite_with(part, target, |a, b| {
                    std::fs::hard_link(a, b)
                })
            )
            .unwrap()
        );
        assert_eq!(report.state(), OpState::Done, "файл опубликован, это успех");
        assert!(
            report.parts_left.is_empty(),
            "сохранённое имя — не недописанная часть"
        );
        assert_eq!(report.notes.len(), 1);
        assert!(report.summary().unwrap().contains(".tn-part-"));
        assert_eq!(std::fs::read(&target).unwrap(), b"payload");
        let target2 = dir.join("viewer-copy");
        let warnings =
            copy_file_as_using(&source, &target2, &CancelToken::new(), |part, target| {
                publish_without_overwrite_with(part, target, |a, b| std::fs::hard_link(a, b))
            })
            .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(".tn-part-"));
        assert_eq!(std::fs::read(&target2).unwrap(), b"payload");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn copy_reports_a_temporary_substitution_during_publication() {
        let dir = temp_dir("copy-publication-substitution");
        let source = dir.join("source");
        let target = dir.join("target");
        let saved = dir.join("saved");
        std::fs::write(&source, b"our data").unwrap();
        let mut report = OpReport::default();
        let error = copy_file_with_publisher(
            &source,
            &target,
            &CancelToken::new(),
            &mut report,
            false,
            None,
            VerifyMode::Off,
            |part, target| {
                std::fs::rename(part, &saved).unwrap();
                std::fs::write(part, b"foreign data").unwrap();
                publish_without_overwrite(part, target)
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("публикация выполнена"));
        assert!(error.wire().contains(&target.display().to_string()));
        assert!(report.possibly_changed.contains(&target));
        assert!(!report.parts_left.is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign data");
        assert_eq!(std::fs::read(&saved).unwrap(), b"our data");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn copy_reports_possible_destination_change_if_publisher_returns_error() {
        let dir = temp_dir("copy-uncertain-error");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"source data").unwrap();
        let mut report = OpReport::default();
        let error = copy_file_with_publisher(
            &source,
            &target,
            &CancelToken::new(),
            &mut report,
            false,
            None,
            VerifyMode::Off,
            |part, target| {
                std::fs::hard_link(part, target).unwrap();
                Err(FsError::Io {
                    path: Some(target.to_path_buf()),
                    message: "simulated remote error".into(),
                })
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("simulated remote error"));
        assert!(report.possibly_changed.contains(&target));
        assert!(!report.parts_left.is_empty());
        assert_eq!(std::fs::read(&target).unwrap(), b"source data");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_reports_the_candidate_temporary_path_on_conflict() {
        struct Occupy {
            target: PathBuf,
            done: AtomicBool,
        }
        impl Control for Occupy {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::write(&self.target, b"foreign").unwrap();
                }
            }
        }
        let dir = temp_dir("save-as-candidate");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"ours").unwrap();
        let control = Occupy {
            target: target.clone(),
            done: AtomicBool::new(false),
        };
        let error = copy_file_as_with(&source, &target, &control).unwrap_err();
        assert_eq!(error.code(), "already-exists");
        assert_eq!(error.path(), Some(target.as_path()));
        let part = error.temporary_path().expect("путь кандидата в ошибке");
        assert!(error.wire().contains(&part.display().to_string()));
        assert_eq!(std::fs::read(part).unwrap(), b"ours");
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_as_cancellation_names_the_incomplete_part() {
        struct CancelAfterBytes(AtomicBool);
        impl Control for CancelAfterBytes {
            fn is_cancelled(&self) -> bool {
                self.0.load(Ordering::SeqCst)
            }
            fn add_bytes(&self, _: u64) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dir = temp_dir("save-as-canceled");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"ours").unwrap();
        let error = copy_file_as_with(&source, &target, &CancelAfterBytes(AtomicBool::new(false)))
            .unwrap_err();
        assert_eq!(error.code(), "canceled");
        let part = error.temporary_path().expect("путь кандидата в ошибке");
        assert!(error.wire().contains(&part.display().to_string()));
        assert_eq!(std::fs::read(part).unwrap(), b"ours");
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// После конфликта временное имя нельзя удалять: его успели заменить чужим файлом.
    #[test]
    fn hard_link_conflict_never_removes_a_replaced_part() {
        let dir = temp_dir("link-conflict-replaced-part");
        let part = dir.join(".tn-part");
        let saved = dir.join("saved");
        let target = dir.join("target");
        std::fs::write(&part, b"ours").unwrap();
        std::fs::write(&target, b"target").unwrap();
        let result = publish_without_overwrite_with(&part, &target, |part, _| {
            std::fs::rename(part, &saved).unwrap();
            std::fs::write(part, b"foreign").unwrap();
            Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
        });
        assert!(matches!(result, Err(FsError::AlreadyExists { .. })));
        assert_eq!(std::fs::read(&part).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"ours");
        assert_eq!(std::fs::read(&target).unwrap(), b"target");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn replaced_part_link_is_not_unlinked_or_chmodded_when_destination_changes() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        struct ReplacePart {
            right: PathBuf,
            foreign: PathBuf,
            target: PathBuf,
            done: AtomicBool,
        }
        impl Control for ReplacePart {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    let part = std::fs::read_dir(&self.right)
                        .unwrap()
                        .flatten()
                        .map(|entry| entry.path())
                        .find(|path| {
                            path.file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with(".tn-part-")
                        })
                        .expect("созданная часть");
                    std::fs::rename(&part, self.right.join("saved-copy")).unwrap();
                    symlink(&self.foreign, &part).unwrap();
                    std::fs::write(&self.target, b"destination has changed").unwrap();
                }
            }
        }
        let dir = temp_dir("part-replacement");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        let foreign = dir.join("foreign");
        std::fs::write(&source, b"payload").unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&foreign, b"private").unwrap();
        std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        let control = ReplacePart {
            right: right.clone(),
            foreign: foreign.clone(),
            target: target.clone(),
            done: AtomicBool::new(false),
        };
        let result = copy_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &control,
            Some(&seen),
        )
        .unwrap();
        assert!(
            matches!(result.error, Some(FsError::ElementChanged { .. })),
            "{result:?}"
        );
        assert_eq!(result.parts_left.len(), 1);
        assert_eq!(std::fs::read_link(&result.parts_left[0]).unwrap(), foreign);
        assert_eq!(
            std::fs::metadata(&foreign).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&foreign).unwrap(), b"private");
        assert_eq!(std::fs::read(right.join("saved-copy")).unwrap(), b"payload");
        assert_eq!(std::fs::read(target).unwrap(), b"destination has changed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn failed_symlink_publication_preserves_and_reports_the_part() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("symlink-publication-conflict");
        let source = dir.join("source");
        let target = dir.join("target");
        symlink("link-content", &source).unwrap();
        std::fs::write(&target, b"foreign").unwrap();
        let mut report = OpReport::default();
        let result = copy_tree(
            &source,
            &target,
            &CancelToken::new(),
            &mut report,
            false,
            None,
            VerifyMode::Off,
            0,
        );
        assert!(
            matches!(result, Err(FsError::AlreadyExists { .. })),
            "{result:?}"
        );
        assert_eq!(report.parts_left.len(), 1);
        assert_eq!(
            std::fs::read_link(&report.parts_left[0]).unwrap(),
            PathBuf::from("link-content")
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `hard_link` публикует файл без замены уже занятого имени.
    #[test]
    fn hard_link_publish_stays_the_default_where_links_exist() {
        let dir = temp_dir("link-ok");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").expect("временное имя");

        let published = publish_without_overwrite_with(&part, &target, |part, target| {
            std::fs::hard_link(part, target)
        })
        .expect("опубликовано");

        assert_eq!(std::fs::read(&target).expect("байты"), b"payload");
        assert_eq!(
            std::fs::read(&part).unwrap(),
            b"payload",
            "путь оставлен на проверку"
        );
        assert_eq!(published, Publication::Linked(part.clone()));
        assert!(published.notes()[0].contains(&part.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn successful_hard_link_never_removes_a_substituted_temporary_name() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("link-success-swapped");
        let part = dir.join("part");
        let target = dir.join("target");
        let saved = dir.join("saved");
        let foreign = dir.join("foreign");
        std::fs::write(&part, b"ours").unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        let published = publish_without_overwrite_with(&part, &target, |part, target| {
            std::fs::hard_link(part, target)?;
            std::fs::rename(part, &saved)?;
            symlink(&foreign, part)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(published, Publication::Linked(part.clone()));
        assert!(published.notes()[0].contains(&part.display().to_string()));
        assert_eq!(std::fs::read_link(&part).unwrap(), foreign);
        assert_eq!(std::fs::read(&target).unwrap(), b"ours");
        assert_eq!(std::fs::read(&saved).unwrap(), b"ours");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn atomic_publication_keeps_an_occupied_target_and_the_part() {
        let dir = temp_dir("atomic-publish-conflict");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"payload").unwrap();
        std::fs::write(&target, b"foreign").unwrap();
        assert!(matches!(
            publish_without_overwrite(&part, &target),
            Err(FsError::AlreadyExists { .. })
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&part).unwrap(), b"payload");
        std::fs::remove_file(&target).unwrap();
        publish_without_overwrite(&part, &target).expect("атомарно опубликовано");
        assert_eq!(std::fs::read(&target).unwrap(), b"payload");
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cross_device_directory_move_keeps_source_and_reports_the_copy() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp_dir("move-dir-exdev");
        let shm = Path::new("/dev/shm");
        let (Ok(local), Ok(remote)) = (std::fs::metadata(&dir), std::fs::metadata(shm)) else {
            return;
        };
        if local.dev() == remote.dev() {
            return;
        }
        let target_root = shm.join(format!("tn-move-test-{}", std::process::id()));
        if let Err(error) = std::fs::create_dir(&target_root) {
            eprintln!("SKIP: второй том недоступен: {error}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let source = dir.join("tree");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("data"), b"payload").unwrap();
        let report = move_entries(
            std::slice::from_ref(&source),
            &target_root,
            ConflictPolicy::Ask,
            &CancelToken::new(),
        )
        .expect("перенос");
        assert_eq!(report.state(), OpState::Partial, "{report:?}");
        assert!(report.summary().unwrap().contains("источник не удалён"));
        assert!(report.created.contains(&target_root.join("tree")));
        assert!(report.moved.is_empty());
        assert_eq!(
            std::fs::read(target_root.join("tree/data")).unwrap(),
            b"payload"
        );
        assert_eq!(std::fs::read(source.join("data")).unwrap(), b"payload");
        let _ = std::fs::remove_dir_all(target_root);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn overwrite_move_keeps_the_source_and_reports_the_replaced_destination() {
        let dir = temp_dir("move-overwrite-partial");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let report = move_entries(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.state(), OpState::Partial, "{report:?}");
        assert!(report.summary().unwrap().contains("источник не удалён"));
        assert!(report.overwritten.contains(&target));
        assert!(report.moved.is_empty());
        assert_eq!(std::fs::read(&source).unwrap(), b"new");
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        // Резерв прежней версии убран после успешной замены: рядом с файлом человека пусто.
        let leftovers: Vec<_> = std::fs::read_dir(&right)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-backup-"))
            .collect();
        assert!(leftovers.is_empty(), "резерв остался: {leftovers:?}");
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cross_device_move_keeps_source_if_child_changes_during_copy() {
        use std::os::unix::fs::MetadataExt;
        struct ChangeChild {
            path: PathBuf,
            changed: AtomicBool,
        }
        impl Control for ChangeChild {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.changed.swap(true, Ordering::SeqCst) {
                    std::fs::write(&self.path, b"modified contents").unwrap();
                }
            }
        }
        let dir = temp_dir("move-dir-exdev-change");
        let shm = Path::new("/dev/shm");
        let (Ok(local), Ok(remote)) = (std::fs::metadata(&dir), std::fs::metadata(shm)) else {
            return;
        };
        if local.dev() == remote.dev() {
            return;
        }
        let target = shm.join(format!("tn-move-change-test-{}", std::process::id()));
        if let Err(error) = std::fs::create_dir(&target) {
            eprintln!("SKIP: второй том недоступен: {error}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let source = dir.join("tree");
        std::fs::create_dir(&source).unwrap();
        let child = source.join("data");
        std::fs::write(&child, b"original").unwrap();
        let control = ChangeChild {
            path: child.clone(),
            changed: AtomicBool::new(false),
        };
        let report = move_entries(
            std::slice::from_ref(&source),
            &target,
            ConflictPolicy::Ask,
            &control,
        )
        .expect("отчёт");
        assert!(
            report.error.is_some(),
            "подмена источника названа: {report:?}"
        );
        assert_eq!(std::fs::read(child).unwrap(), b"modified contents");
        assert!(report.created.contains(&target.join("tree")));
        let _ = std::fs::remove_dir_all(target);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cancellation_before_move_verification_keeps_source_and_names_copy() {
        use std::os::unix::fs::MetadataExt;
        struct CancelAfterPublication {
            target: PathBuf,
            completed: std::sync::atomic::AtomicUsize,
        }
        impl Control for CancelAfterPublication {
            fn is_cancelled(&self) -> bool {
                self.target.exists()
            }
            fn add_file(&self) {
                self.completed.fetch_add(1, Ordering::SeqCst);
            }
        }
        let dir = temp_dir("move-dir-exdev-cancel-check");
        let shm = Path::new("/dev/shm");
        let (Ok(local), Ok(remote)) = (std::fs::metadata(&dir), std::fs::metadata(shm)) else {
            return;
        };
        if local.dev() == remote.dev() {
            return;
        }
        let target_root = shm.join(format!("tn-move-cancel-test-{}", std::process::id()));
        if let Err(error) = std::fs::create_dir(&target_root) {
            eprintln!("SKIP: второй том недоступен: {error}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let source = dir.join("file");
        std::fs::write(&source, b"payload").unwrap();
        let target = target_root.join("file");
        let control = CancelAfterPublication {
            target: target.clone(),
            completed: std::sync::atomic::AtomicUsize::new(0),
        };
        let report = move_entries(
            std::slice::from_ref(&source),
            &target_root,
            ConflictPolicy::Ask,
            &control,
        )
        .expect("отчёт");
        assert!(report.canceled, "отмена названа: {report:?}");
        assert!(report.error.is_none(), "отмена не ошибка: {report:?}");
        assert_eq!(report.state(), OpState::Partial);
        assert_eq!(std::fs::read(&source).unwrap(), b"payload");
        assert_eq!(std::fs::read(&target).unwrap(), b"payload");
        assert!(report.created.contains(&target), "копия названа");
        assert!(report.moved.is_empty(), "перенос не объявлен завершённым");
        assert_eq!(control.completed.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(target_root);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Каталог появился **между** сверкой назначения и созданием корня.
    /// Раньше в него писали молча; теперь при «спросить» — вопрос, и внутрь не легло ничего.
    #[test]
    fn a_root_that_appeared_while_we_looked_asks_instead_of_taking_the_foreign_tree() {
        let dir = temp_dir("foreign-root");
        let source = dir.join("left/fresh");
        let destination = dir.join("right");
        std::fs::create_dir_all(&source).expect("источник");
        std::fs::create_dir_all(&destination).expect("назначение");
        std::fs::write(source.join("a.txt"), b"ours").expect("файл");

        let foreign_root = destination.join("fresh");
        let during = || {
            std::fs::create_dir_all(&foreign_root).expect("чужой каталог");
            std::fs::write(foreign_root.join("theirs.txt"), b"not ours").expect("чужой файл");
        };
        let mut report = OpReport::default();
        let out = one_entry_hooked(
            &source,
            &destination,
            ConflictPolicy::Ask,
            &CancelToken::new(),
            false,
            None,
            &mut report,
            None,
            &|| {},
            &during,
            VerifyMode::Off,
        )
        .expect("ответ, а не падение");

        assert!(out.pending.is_some(), "спросили, а не вошли: {out:?}");
        assert!(
            !foreign_root.join("a.txt").exists(),
            "в чужой каталог ничего не легло"
        );
        assert_eq!(
            std::fs::read(foreign_root.join("theirs.txt")).expect("чужой файл"),
            b"not ours"
        );
    }

    #[test]
    fn conflict_requires_a_destination_snapshot_and_uses_its_real_type() {
        let dir = temp_dir("conflict-snapshot-required");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::create_dir(&source).unwrap();
        let shot = snapshot(&source).unwrap();
        assert!(matches!(
            pending_conflict(&source, &shot, &target),
            Err(FsError::NotFound { .. })
        ));
        std::fs::write(&target, b"foreign file").unwrap();
        let pending = pending_conflict(&source, &shot, &target).unwrap();
        assert!(
            !pending.both_dirs,
            "файл не каталог даже если источник — каталог"
        );
        assert!(pending.seen.is_some());
        std::fs::remove_file(&target).unwrap();
        std::fs::create_dir(&target).unwrap();
        let pending = pending_conflict(&source, &shot, &target).unwrap();
        assert!(pending.both_dirs);
        assert!(
            pending
                .seen
                .unwrap()
                .same_element(&snapshot(&target).unwrap())
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn directory_appearing_after_selection_is_not_merged_without_an_answer() {
        for policy in [
            ConflictPolicy::Ask,
            ConflictPolicy::Skip,
            ConflictPolicy::KeepBoth,
        ] {
            for (early, moving) in [(true, false), (true, true), (false, false)] {
                let dir = temp_dir("foreign-root-both-windows");
                let source = dir.join("left/tree");
                let destination = dir.join("right");
                let target = destination.join("tree");
                std::fs::create_dir_all(&source).unwrap();
                std::fs::create_dir_all(&destination).unwrap();
                std::fs::write(source.join("ours"), b"ours").unwrap();
                let create = || {
                    std::fs::create_dir(&target).unwrap();
                    std::fs::write(target.join("foreign"), b"foreign").unwrap();
                };
                let mut outer = OpReport::default();
                let result = one_entry_hooked(
                    &source,
                    &destination,
                    policy,
                    &CancelToken::new(),
                    moving,
                    None,
                    &mut outer,
                    None,
                    &|| {
                        if early {
                            create();
                        }
                    },
                    &|| {
                        if !early {
                            create();
                        }
                    },
                    VerifyMode::Off,
                );
                match policy {
                    ConflictPolicy::Ask => assert!(result.unwrap().pending.is_some()),
                    ConflictPolicy::Skip => assert!(result.unwrap().skipped.contains(&source)),
                    ConflictPolicy::KeepBoth => {
                        assert!(matches!(result, Err(FsError::AlreadyExists { .. })))
                    }
                    _ => unreachable!(),
                }
                assert_eq!(std::fs::read(target.join("foreign")).unwrap(), b"foreign");
                assert!(
                    !target.join("ours").exists(),
                    "чужой каталог не объединён при {policy:?}, early={early}, moving={moving}"
                );
                assert_eq!(std::fs::read(source.join("ours")).unwrap(), b"ours");
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn simulated_uncertain_directory_error_is_reported_even_on_first_path() {
        let dir = temp_dir("uncertain-delete-first");
        let tree = dir.join("tree");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("first"), b"a").unwrap();
        std::fs::write(tree.join("second"), b"b").unwrap();
        let later = dir.join("later");
        std::fs::write(&later, b"keep").unwrap();
        let report = remove_with(
            &[tree.clone(), later.clone()],
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, mode| {
                remove_one_checked_with(path, None, mode, &NeverControl, |path| {
                    remove_directory_with(path, |path| {
                        std::fs::remove_file(path.join("first"))?;
                        Err(std::io::Error::other("simulated partial recursive failure"))
                    })
                })
            },
        )
        .unwrap();
        assert_eq!(report.state(), OpState::Partial);
        assert_eq!(report.items(), 0);
        assert!(report.removed.is_empty());
        assert_eq!(report.possibly_changed, vec![tree.clone()]);
        let summary = report.summary().unwrap();
        assert!(
            summary.contains("результат изменения неизвестен")
                && summary.contains(&tree.display().to_string())
        );
        assert!(!tree.join("first").exists());
        assert_eq!(std::fs::read(tree.join("second")).unwrap(), b"b");
        assert_eq!(std::fs::read(later).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn simulated_uncertain_directory_error_keeps_completed_paths() {
        let dir = temp_dir("uncertain-delete-after");
        let first = dir.join("first");
        let tree = dir.join("tree");
        let later = dir.join("later");
        std::fs::write(&first, b"one").unwrap();
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("a"), b"a").unwrap();
        std::fs::write(tree.join("b"), b"b").unwrap();
        std::fs::write(&later, b"keep").unwrap();
        let confirmed: Vec<_> = [&first, &tree, &later]
            .into_iter()
            .map(|path| confirm(path).unwrap())
            .collect();
        let report = remove_exact_with(
            &confirmed,
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, given, mode| {
                remove_one_checked_with(path, Some(given), mode, &NeverControl, |path| {
                    remove_directory_with(path, |path| {
                        std::fs::remove_file(path.join("a"))?;
                        Err(std::io::Error::other("partial deletion"))
                    })
                })
            },
        )
        .unwrap();
        assert_eq!(report.state(), OpState::Partial);
        assert_eq!(report.removed, vec![first.clone()]);
        assert_eq!(report.possibly_changed, vec![tree.clone()]);
        assert_eq!(report.items(), 1);
        assert!(!first.exists() && !tree.join("a").exists());
        assert_eq!(std::fs::read(tree.join("b")).unwrap(), b"b");
        assert_eq!(std::fs::read(later).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nonempty_directory_is_removed_with_its_contents() {
        let dir = temp_dir("recursive-delete");
        let tree = dir.join("tree");
        std::fs::create_dir_all(tree.join("inner")).unwrap();
        std::fs::write(tree.join("keep"), b"valuable").unwrap();
        std::fs::write(tree.join("inner/deep"), b"deep").unwrap();
        let chosen = confirm(&tree).unwrap();
        let report = remove_exact(&[chosen], DeleteMode::Permanent, &CancelToken::new()).unwrap();
        assert_eq!(report.state(), OpState::Done, "{report:?}");
        assert!(!tree.exists(), "дерево снято целиком");
        assert_eq!(report.dirs, 2, "выбранный каталог и вложенный");
        assert_eq!(report.files, 2);
        assert_eq!(report.bytes, 8 + 4);
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("снято вложенных записей")),
            "{report:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Контрпример к идее «открыли запись и unlinkat по родителю удалит именно её».
    /// Внутри изолированного каталога подменяем имя после открытия; дескриптор по-прежнему
    /// указывает на старый файл, но unlinkat удаляет новую запись под тем же именем.
    #[cfg(target_os = "linux")]
    #[test]
    fn directory_fd_and_open_file_do_not_make_unlinkat_identity_checked() {
        use rustix::fs::{self, AtFlags, Mode, OFlags};
        use std::io::Read;
        let dir = temp_dir("unlinkat-identity-counterexample");
        let chosen = dir.join("chosen");
        let original = dir.join("original");
        std::fs::write(&chosen, b"original").unwrap();
        let mut opened = std::fs::File::open(&chosen).unwrap();
        let parent = fs::open(
            &dir,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        std::fs::rename(&chosen, &original).unwrap();
        std::fs::write(&chosen, b"foreign").unwrap();
        fs::unlinkat(&parent, "chosen", AtFlags::empty()).unwrap();
        let mut bytes = Vec::new();
        opened.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"original", "открытый файл остался прежним");
        assert_eq!(std::fs::read(&original).unwrap(), b"original");
        assert!(
            !chosen.exists(),
            "unlinkat снял новую запись, не открытый файл"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Контрпример для удаления уже перенесённой записи: FD и совпавший inode до `unlinkat`
    /// не привязывают удаление к этому объекту. Процесс того же UID может заменить имя внутри
    /// приватного stage, и syscall снимет новую запись под тем же именем.
    #[cfg(target_os = "linux")]
    #[test]
    fn quarantined_name_can_be_replaced_after_identity_check_before_unlinkat() {
        use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
        use std::os::unix::fs::PermissionsExt;

        let root = temp_dir("unlink-staged-identity-counterexample");
        let selected = root.join("selected");
        let stage_path = root.join(".tn-delete-stage-test");
        let saved = root.join("saved-selected");
        std::fs::write(&selected, b"selected").unwrap();
        std::fs::create_dir(&stage_path).unwrap();
        std::fs::set_permissions(&stage_path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let parent = fs::open(
            &root,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        let stage = fs::openat(
            &parent,
            ".tn-delete-stage-test",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        fs::renameat_with(
            &parent,
            "selected",
            &stage,
            "selected",
            RenameFlags::NOREPLACE,
        )
        .unwrap();
        let selected_fd = fs::openat(
            &stage,
            "selected",
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        let held = fs::fstat(&selected_fd).unwrap();
        let named = fs::statat(&stage, "selected", AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert_eq!((held.st_dev, held.st_ino), (named.st_dev, named.st_ino));

        std::fs::rename(stage_path.join("selected"), &saved).unwrap();
        std::fs::write(stage_path.join("selected"), b"replacement").unwrap();
        fs::unlinkat(&stage, "selected", AtFlags::empty()).unwrap();

        assert_eq!(std::fs::read(&saved).unwrap(), b"selected");
        assert!(!stage_path.join("selected").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Контрпример именно для уборки пустого stage: сравнение открытого каталога с именем
    /// не привязывает последующий `unlinkat(REMOVEDIR)` к тому же inode. Под тем же UID имя
    /// можно заменить после проверки; syscall снимет новую пустую папку, а старый stage останется
    /// под другим именем. Это граница гарантии, а не допустимый сценарий удаления чужих данных.
    #[cfg(target_os = "linux")]
    #[test]
    fn rmdir_by_name_can_remove_a_replacement_empty_stage_after_identity_check() {
        use rustix::fs::{self, AtFlags, Mode, OFlags};
        use std::os::unix::fs::PermissionsExt;

        let root = temp_dir("rmdir-stage-identity-counterexample");
        let stage_name = std::ffi::OsStr::new(".tn-delete-stage-test");
        let stage = root.join(stage_name);
        let moved_stage = root.join("moved-stage");
        std::fs::create_dir(&stage).unwrap();
        std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o700)).unwrap();
        let parent = fs::open(
            &root,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        let stage_fd = fs::openat(
            &parent,
            stage_name,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();

        // Это те же две проверки, которыми начинается cleanup: открытый объект совпадает
        // с текущим именем. Между ними и unlinkat другой процесс того же UID может вмешаться.
        let held = fs::fstat(&stage_fd).unwrap();
        let named = fs::statat(&parent, stage_name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert_eq!((held.st_dev, held.st_ino), (named.st_dev, named.st_ino));

        std::fs::rename(&stage, &moved_stage).unwrap();
        std::fs::create_dir(&stage).unwrap();
        let replacement = fs::statat(&parent, stage_name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert_ne!(
            (held.st_dev, held.st_ino),
            (replacement.st_dev, replacement.st_ino)
        );

        fs::unlinkat(&parent, stage_name, AtFlags::REMOVEDIR).unwrap();

        assert!(
            !stage.exists(),
            "rmdir снял пустую папку, появившуюся под тем же именем"
        );
        assert!(
            moved_stage.is_dir(),
            "исходный stage сохранился под новым именем"
        );
        let still_held = fs::fstat(&stage_fd).unwrap();
        assert_eq!(
            (held.st_dev, held.st_ino),
            (still_held.st_dev, still_held.st_ino)
        );

        // Граница ущерба от этого syscall: непустую замену `rmdir` не снимает.
        let guarded_name = std::ffi::OsStr::new(".tn-delete-stage-nonempty-test");
        let guarded = root.join(guarded_name);
        let moved_guarded = root.join("moved-nonempty-stage");
        std::fs::create_dir(&guarded).unwrap();
        std::fs::set_permissions(&guarded, std::fs::Permissions::from_mode(0o700)).unwrap();
        let guarded_fd = fs::openat(
            &parent,
            guarded_name,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        let guarded_held = fs::fstat(&guarded_fd).unwrap();
        let guarded_named = fs::statat(&parent, guarded_name, AtFlags::SYMLINK_NOFOLLOW).unwrap();
        assert_eq!(
            (guarded_held.st_dev, guarded_held.st_ino),
            (guarded_named.st_dev, guarded_named.st_ino)
        );
        std::fs::rename(&guarded, &moved_guarded).unwrap();
        std::fs::create_dir(&guarded).unwrap();
        std::fs::write(guarded.join("marker"), b"keep").unwrap();
        assert_eq!(
            fs::unlinkat(&parent, guarded_name, AtFlags::REMOVEDIR),
            Err(rustix::io::Errno::NOTEMPTY)
        );
        assert_eq!(std::fs::read(guarded.join("marker")).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_restores_a_nested_file_substituted_after_stat_before_quarantine() {
        use rustix::fs::{Mode, OFlags};

        let root = temp_dir("nested-leaf-quarantine-race");
        let tree = root.join("tree");
        let leaf = tree.join("leaf");
        let saved = root.join("saved");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(&leaf, b"selected").unwrap();
        let parent = std::fs::File::from(
            rustix::fs::open(
                &root,
                OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .unwrap(),
        );
        let mut injected = false;
        let failure = crate::delete::remove_tree_with(
            &parent,
            std::ffi::OsStr::new("tree"),
            &tree,
            &CancelToken::new(),
            || {
                assert!(!injected, "в дереве единственный лист");
                injected = true;
                std::fs::rename(&leaf, &saved).unwrap();
                std::fs::write(&leaf, b"foreign").unwrap();
            },
        )
        .unwrap_err();
        match failure {
            crate::delete::Failure::Partial {
                error,
                removed,
                leftovers,
            } => {
                assert!(
                    matches!(error.as_ref(), FsError::ElementChanged { .. }),
                    "{error:?}"
                );
                assert_eq!(removed.files, 0);
                assert!(leftovers.contains(&leaf), "{leftovers:?}");
            }
            crate::delete::Failure::Canceled { .. } => panic!("не ожидалась отмена"),
        }
        assert!(injected);
        assert_eq!(std::fs::read(&saved).unwrap(), b"selected");
        assert_eq!(std::fs::read(&leaf).unwrap(), b"foreign");
        let remaining: Vec<_> = std::fs::read_dir(&tree)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(remaining, vec![std::ffi::OsString::from("leaf")]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_restores_a_nested_directory_substituted_before_quarantine() {
        use rustix::fs::{Mode, OFlags};

        let root = temp_dir("nested-directory-quarantine-race");
        let tree = root.join("tree");
        let child = tree.join("child");
        let saved = root.join("saved");
        std::fs::create_dir(&tree).unwrap();
        std::fs::create_dir(&child).unwrap();
        let parent = std::fs::File::from(
            rustix::fs::open(
                &root,
                OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .unwrap(),
        );
        let mut injected = false;
        let failure = crate::delete::remove_tree_with(
            &parent,
            std::ffi::OsStr::new("tree"),
            &tree,
            &CancelToken::new(),
            || {
                assert!(!injected, "в дереве единственный пустой каталог");
                injected = true;
                std::fs::rename(&child, &saved).unwrap();
                std::fs::create_dir(&child).unwrap();
            },
        )
        .unwrap_err();
        match failure {
            crate::delete::Failure::Partial {
                error,
                removed,
                leftovers,
            } => {
                assert!(
                    matches!(error.as_ref(), FsError::ElementChanged { .. }),
                    "{error:?}"
                );
                assert_eq!(removed.dirs, 0);
                assert!(leftovers.contains(&child), "{leftovers:?}");
            }
            crate::delete::Failure::Canceled { .. } => panic!("не ожидалась отмена"),
        }
        assert!(injected);
        assert!(
            saved.is_dir(),
            "выбранный каталог сохранён под резервным именем"
        );
        assert!(
            child.is_dir(),
            "подставленный каталог восстановлен без удаления"
        );
        assert_eq!(std::fs::read_dir(&tree).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_refuses_a_replaced_parent_before_unlink() {
        let root = temp_dir("unlink-parent-before-check");
        let parent = root.join("parent");
        let saved = root.join("saved");
        std::fs::create_dir(&parent).unwrap();
        let selected = parent.join("file");
        std::fs::write(&selected, b"selected").unwrap();
        let chosen = confirm(&selected).unwrap();
        let failure = remove_one_checked_linux_with(
            &selected,
            Some(&chosen),
            DeleteMode::Permanent,
            &CancelToken::new(),
            || {
                std::fs::rename(&parent, &saved).unwrap();
                std::fs::create_dir(&parent).unwrap();
                std::fs::write(&selected, b"foreign").unwrap();
            },
            || {},
        )
        .err()
        .expect("подменённый родитель");
        assert!(!failure.possible_change);
        assert!(matches!(*failure.error, FsError::ElementChanged { .. }));
        assert_eq!(std::fs::read(&selected).unwrap(), b"foreign");
        assert_eq!(std::fs::read(saved.join("file")).unwrap(), b"selected");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_refuses_a_parent_swap_before_quarantining_the_entry() {
        let root = temp_dir("unlink-parent-after-check");
        let parent = root.join("parent");
        let saved = root.join("saved");
        std::fs::create_dir(&parent).unwrap();
        let selected = parent.join("file");
        std::fs::write(&selected, b"selected").unwrap();
        let chosen = confirm(&selected).unwrap();
        let error = remove_exact_with(
            &[chosen],
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, expected, mode| {
                remove_one_checked_linux_with(
                    path,
                    Some(expected),
                    mode,
                    &CancelToken::new(),
                    || {},
                    || {
                        std::fs::rename(&parent, &saved).unwrap();
                        std::fs::create_dir(&parent).unwrap();
                        std::fs::write(&selected, b"foreign").unwrap();
                    },
                )
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert_eq!(std::fs::read(&selected).unwrap(), b"foreign");
        assert_eq!(std::fs::read(saved.join("file")).unwrap(), b"selected");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(all(target_os = "linux", feature = "experimental-linux-delete"))]
    #[test]
    fn staged_deletion_keeps_the_tree_and_names_its_new_location() {
        let root = temp_dir("delete-stage-tree");
        let source = root.join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("child"), b"valuable").unwrap();
        let report =
            stage_directory_for_deletion(&confirm(&source).unwrap(), &CancelToken::new(), || {})
                .unwrap();
        assert_eq!(report.state(), OpState::Partial);
        assert!(matches!(report.error, Some(FsError::Unsupported { .. })));
        assert_eq!(report.moved.len(), 1);
        assert_eq!(report.moved[0].0, source);
        assert_eq!(
            std::fs::read(report.moved[0].1.join("child")).unwrap(),
            b"valuable"
        );
        assert_eq!(report.created.len(), 1);
        assert!(!source.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(all(target_os = "linux", feature = "experimental-linux-delete"))]
    #[test]
    fn staged_deletion_names_both_paths_if_source_is_swapped_during_rename() {
        let root = temp_dir("delete-stage-race");
        let source = root.join("source");
        let saved = root.join("saved");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("child"), b"chosen").unwrap();
        let report =
            stage_directory_for_deletion(&confirm(&source).unwrap(), &CancelToken::new(), || {
                std::fs::rename(&source, &saved).unwrap();
                std::fs::create_dir(&source).unwrap();
                std::fs::write(source.join("child"), b"foreign").unwrap();
            })
            .unwrap();
        let staged = report.created[0].join("item");
        assert_eq!(report.state(), OpState::Partial);
        assert!(report.moved.is_empty());
        assert!(report.possibly_changed.contains(&source));
        assert!(report.possibly_changed.contains(&staged));
        assert_eq!(std::fs::read(saved.join("child")).unwrap(), b"chosen");
        assert_eq!(std::fs::read(staged.join("child")).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(all(target_os = "linux", feature = "experimental-linux-delete"))]
    #[test]
    fn staged_deletion_stops_before_rename_when_canceled() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CancelAfterStage(AtomicUsize);
        impl Control for CancelAfterStage {
            fn is_cancelled(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst) > 0
            }
        }
        let root = temp_dir("delete-stage-cancel");
        let source = root.join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("child"), b"chosen").unwrap();
        let report = stage_directory_for_deletion(
            &confirm(&source).unwrap(),
            &CancelAfterStage(AtomicUsize::new(0)),
            || panic!("отмена до переноса"),
        )
        .unwrap();
        assert_eq!(report.state(), OpState::Partial);
        assert!(matches!(report.error, Some(FsError::Canceled)));
        assert!(report.moved.is_empty());
        assert_eq!(std::fs::read(source.join("child")).unwrap(), b"chosen");
        assert_eq!(report.created.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_restores_a_file_substituted_before_quarantine() {
        let root = temp_dir("unlink-entry-after-check");
        let selected = root.join("file");
        let saved = root.join("saved");
        std::fs::write(&selected, b"selected").unwrap();
        let chosen = confirm(&selected).unwrap();
        let error = remove_exact_with(
            &[chosen],
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, expected, mode| {
                remove_one_checked_linux_with(
                    path,
                    Some(expected),
                    mode,
                    &CancelToken::new(),
                    || {},
                    || {
                        std::fs::rename(&selected, &saved).unwrap();
                        std::fs::write(&selected, b"foreign").unwrap();
                    },
                )
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert_eq!(std::fs::read(&saved).unwrap(), b"selected");
        assert_eq!(std::fs::read(&selected).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_restores_a_directory_substituted_before_quarantine() {
        let root = temp_dir("rmdir-entry-after-check");
        let selected = root.join("directory");
        let saved = root.join("saved");
        std::fs::create_dir(&selected).unwrap();
        let chosen = confirm(&selected).unwrap();
        let error = remove_exact_with(
            &[chosen],
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, expected, mode| {
                remove_one_checked_linux_with(
                    path,
                    Some(expected),
                    mode,
                    &CancelToken::new(),
                    || {},
                    || {
                        std::fs::rename(&selected, &saved).unwrap();
                        std::fs::create_dir(&selected).unwrap();
                    },
                )
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert!(saved.is_dir());
        assert!(selected.is_dir());
        assert_eq!(std::fs::read_dir(&selected).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_restores_a_tree_changed_before_quarantine() {
        let root = temp_dir("unlink-tree-after-check");
        let selected = root.join("tree");
        let chosen_file = selected.join("chosen");
        let late_file = selected.join("late");
        std::fs::create_dir(&selected).unwrap();
        std::fs::write(&chosen_file, b"chosen").unwrap();
        let chosen = confirm(&selected).unwrap();
        let error = remove_exact_with(
            &[chosen],
            DeleteMode::Permanent,
            &CancelToken::new(),
            |path, expected, mode| {
                remove_one_checked_linux_with(
                    path,
                    Some(expected),
                    mode,
                    &CancelToken::new(),
                    || {},
                    || std::fs::write(&late_file, b"late").unwrap(),
                )
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert_eq!(std::fs::read(&chosen_file).unwrap(), b"chosen");
        assert_eq!(std::fs::read(&late_file).unwrap(), b"late");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_refuses_a_group_or_world_writable_non_sticky_parent() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_dir("delete-shared-parent");
        let selected = root.join("file");
        std::fs::write(&selected, b"keep").unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        let error = remove_exact(
            &[confirm(&selected).unwrap()],
            DeleteMode::Permanent,
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(matches!(error, FsError::Unsupported { .. }));
        assert_eq!(std::fs::read(&selected).unwrap(), b"keep");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_preserves_another_hard_link() {
        let root = temp_dir("unlink-hard-link");
        let selected = root.join("selected");
        let other = root.join("other");
        std::fs::write(&selected, b"keep through other name").unwrap();
        std::fs::hard_link(&selected, &other).unwrap();
        let report = remove_exact(
            &[confirm(&selected).unwrap()],
            DeleteMode::Permanent,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.state(), OpState::Done);
        assert_eq!(report.removed, vec![selected.clone()]);
        assert_eq!(std::fs::read(other).unwrap(), b"keep through other name");
        assert!(!selected.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_delete_refuses_a_replaced_entry_before_opening_it() {
        let root = temp_dir("unlink-entry-before-check");
        let selected = root.join("file");
        let saved = root.join("saved");
        std::fs::write(&selected, b"selected").unwrap();
        let chosen = confirm(&selected).unwrap();
        let failure = remove_one_checked_linux_with(
            &selected,
            Some(&chosen),
            DeleteMode::Permanent,
            &CancelToken::new(),
            || {
                std::fs::rename(&selected, &saved).unwrap();
                std::fs::write(&selected, b"foreign").unwrap();
            },
            || {},
        )
        .err()
        .expect("подменённая запись");
        assert!(!failure.possible_change);
        assert!(matches!(*failure.error, FsError::ElementChanged { .. }));
        assert_eq!(std::fs::read(&selected).unwrap(), b"foreign");
        assert_eq!(std::fs::read(saved).unwrap(), b"selected");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn directory_becoming_nonempty_after_snapshot_is_not_removed() {
        let dir = temp_dir("directory-late-child");
        let tree = dir.join("tree");
        std::fs::create_dir(&tree).unwrap();
        let chosen = confirm(&tree).unwrap();
        let child = tree.join("new");
        let failure =
            remove_one_checked_with(&tree, Some(&chosen), DeleteMode::Permanent, &NeverControl, |path| {
                std::fs::write(&child, b"foreign").unwrap();
                remove_directory(path)
            })
            .err()
            .expect("новый файл препятствует удалению");
        assert!(!failure.possible_change);
        assert!(
            failure
                .error
                .wire()
                .contains("рекурсивное удаление временно отключено")
        );
        assert_eq!(std::fs::read(child).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_directory_can_still_be_removed() {
        let dir = temp_dir("delete-empty-dir");
        let tree = dir.join("tree");
        std::fs::create_dir(&tree).unwrap();
        let report = remove_exact(
            &[confirm(&tree).unwrap()],
            DeleteMode::Permanent,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(report.dirs, 1);
        assert_eq!(report.state(), OpState::Done);
        assert!(!tree.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Отмена проверяется до всякой работы с корзиной: отменённый запуск не смотрит на диск
    /// и ничего не переносит (и уж точно не удаляет).
    #[test]
    fn a_cancelled_trash_run_touches_nothing() {
        let missing = PathBuf::from("/tn-missing-trash-guard-test");
        let token = CancelToken::new();
        token.cancel();
        let report = remove(&[missing], DeleteMode::Trash, &token).unwrap();
        assert_eq!(report.state(), OpState::Canceled);
        assert!(report.moved.is_empty() && report.removed.is_empty());
        assert_eq!(
            remove_exact(&[], DeleteMode::Trash, &CancelToken::new())
                .unwrap()
                .items(),
            0
        );
    }

    #[test]
    fn cancellation_after_a_named_effect_is_partial_even_without_a_count() {
        let path = PathBuf::from("/named-root");
        let none = OpReport {
            canceled: true,
            ..OpReport::default()
        };
        assert_eq!(none.state(), OpState::Canceled);
        let created = OpReport {
            canceled: true,
            created: vec![path],
            ..OpReport::default()
        };
        assert_eq!(created.items(), 0);
        assert_eq!(created.state(), OpState::Partial);
        assert!(created.summary().unwrap().contains("/named-root"));
        let counted = OpReport {
            canceled: true,
            files: 1,
            ..OpReport::default()
        };
        assert_eq!(counted.state(), OpState::Partial);
    }

    #[test]
    fn a_simulated_directory_failure_warns_that_the_result_is_unknown() {
        let dir = temp_dir("partial-recursive-delete");
        let tree = dir.join("tree");
        std::fs::create_dir(&tree).expect("каталог");
        std::fs::write(tree.join("first"), b"a").expect("первый файл");
        std::fs::write(tree.join("second"), b"b").expect("второй файл");
        let error = remove_directory_with(&tree, |path| {
            std::fs::remove_file(path.join("first"))?;
            Err(std::io::Error::other("сбой после удаления первого файла"))
        })
        .expect_err("неполное удаление");
        assert!(
            error
                .error
                .wire()
                .contains("результат может быть неизвестен")
        );
        assert!(!tree.join("first").exists());
        assert_eq!(
            std::fs::read(tree.join("second")).expect("второй файл цел"),
            b"b"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_move_does_not_delete_a_tree_if_a_copied_file_was_changed_or_removed() {
        struct DamageCopy {
            target: PathBuf,
            remove: bool,
        }
        impl Control for DamageCopy {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_file(&self) {
                if self.remove {
                    std::fs::remove_file(&self.target).expect("удалить копию");
                } else {
                    std::fs::write(&self.target, b"evil")
                        .expect("изменить копию без смены размера");
                }
            }
        }
        for remove in [false, true] {
            let dir = temp_dir("move-tree-copy-damaged");
            let source = dir.join("left/tree");
            let destination = dir.join("right");
            let target = destination.join("tree");
            std::fs::create_dir_all(&source).expect("источник");
            std::fs::create_dir_all(&target).expect("существующее назначение для слияния");
            std::fs::write(source.join("file"), b"good").expect("исходный файл");
            let control = DamageCopy {
                target: target.join("file"),
                remove,
            };
            let report = move_with(
                &[source.clone()],
                &destination,
                ConflictPolicy::Overwrite,
                &control,
                VerifyMode::Off,
            )
            .expect("частичный отчёт");
            assert!(
                report.error.is_some(),
                "повреждение копии названо: {report:?}"
            );
            assert!(
                report.merged.contains(&target),
                "копирование в чужой каталог названо: {report:?}"
            );
            assert_eq!(
                std::fs::read(source.join("file")).expect("исходник сохранён"),
                b"good"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_move_does_not_delete_a_symlink_if_its_copy_was_replaced() {
        use std::os::unix::fs::symlink as make_link;
        struct ReplaceCopy(PathBuf);
        impl Control for ReplaceCopy {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_file(&self) {
                std::fs::remove_file(&self.0).expect("убрать копию ссылки");
                make_link("another-target", &self.0).expect("другая ссылка");
            }
        }
        let dir = temp_dir("move-symlink-copy-changed");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).expect("источник");
        std::fs::create_dir(&right).expect("назначение");
        let source = left.join("link");
        let target = right.join("link");
        make_link("original-target", &source).expect("исходная ссылка");
        std::fs::write(&target, b"old target").expect("занятое назначение");
        let report = move_with(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &ReplaceCopy(target),
            VerifyMode::Off,
        )
        .expect("частичный отчёт");
        assert!(report.error.is_some(), "подмена копии названа: {report:?}");
        assert_eq!(
            std::fs::read_link(&source).expect("исходная ссылка сохранена"),
            PathBuf::from("original-target")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_warnings_are_not_hidden_by_a_later_error() {
        let report = OpReport {
            error: Some(FsError::Io {
                path: None,
                message: "следующий шаг не удался".to_string(),
            }),
            notes: vec!["не убран резерв .tn-backup-example".to_string()],
            ..OpReport::default()
        };
        let summary = report.summary().expect("итог");
        assert!(summary.contains("следующий шаг не удался"), "{summary}");
        assert!(summary.contains(".tn-backup-example"), "{summary}");
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_publication_preserves_the_symlink_itself() {
        use std::os::unix::fs::symlink as make_link;
        let dir = temp_dir("overwrite-symlink");
        let part = dir.join("part");
        let target = dir.join("target");
        make_link("nonexistent-destination", &part).expect("часть-ссылка");
        std::fs::write(&target, b"old").expect("старое назначение");
        let notes = publish(&part, &target).expect("публикация");
        assert!(
            notes.is_empty(),
            "рядом с файлом ничего не осталось: {notes:?}"
        );
        assert_eq!(
            std::fs::read_link(&target).expect("ссылка"),
            PathBuf::from("nonexistent-destination")
        );
        assert!(std::fs::symlink_metadata(&part).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwrite_without_atomic_backup_refuses_before_touching_target() {
        let dir = temp_dir("backup-unsupported");
        let part = dir.join("part");
        let target = dir.join("target");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let error = publish_with_rename(
            &part,
            &target,
            |_| {},
            |_| panic!("назначение не снималось"),
            |_, _| None,
        )
        .unwrap_err();
        assert!(error.wire().contains("назначение не снималось"));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read(&part).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn failed_publication_never_restores_a_substituted_backup_by_path() {
        let dir = temp_dir("backup-return-swapped");
        let part = dir.join("part");
        let target = dir.join("target");
        let saved = dir.join("saved-old");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let mut planted = None;
        let mut calls = 0;
        let error = publish_with_rename(
            &part,
            &target,
            |_| {},
            |_| {
                let backup = std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".tn-backup-")
                    })
                    .unwrap();
                std::fs::rename(&backup, &saved).unwrap();
                std::fs::write(&backup, b"foreign").unwrap();
                planted = Some(backup);
            },
            |from, to| {
                calls += 1;
                if calls == 1 {
                    atomic_rename_no_replace(from, to)
                } else {
                    Some(Err(std::io::Error::other("сбой публикации")))
                }
            },
        )
        .unwrap_err();
        let backup = planted.unwrap();
        assert_eq!(
            calls, 1,
            "подменённый резерв обнаружен до публикации; автовозврата нет"
        );
        assert!(error.wire().contains(&backup.display().to_string()));
        assert!(!target.exists());
        assert_eq!(std::fs::read(&backup).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"old");
        assert_eq!(std::fs::read(&part).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn missing_backup_after_reservation_names_backup_and_destination() {
        let dir = temp_dir("missing-backup");
        let part = dir.join("part");
        let target = dir.join("target");
        let saved = dir.join("saved-old");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let mut backup = None;
        let error = publish_with_hooks(
            &part,
            &target,
            |_| {},
            |_| {
                let name = std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".tn-backup-")
                    })
                    .unwrap();
                std::fs::rename(&name, &saved).unwrap();
                backup = Some(name);
            },
        )
        .unwrap_err();
        assert!(
            error
                .wire()
                .contains(&backup.unwrap().display().to_string())
        );
        assert!(error.wire().contains(&target.display().to_string()));
        assert!(!target.exists());
        assert_eq!(std::fs::read(saved).unwrap(), b"old");
        assert_eq!(std::fs::read(part).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn occupied_backup_name_is_not_replaced_or_target_moved() {
        let dir = temp_dir("backup-slot-race");
        let part = dir.join("part");
        let target = dir.join("target");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let mut planted = None;
        let error = publish_with_hooks(
            &part,
            &target,
            |backup| {
                std::fs::write(backup, b"foreign").unwrap();
                planted = Some(backup.to_path_buf());
            },
            |_| panic!("резерв не должен быть занят"),
        );
        assert!(error.is_err());
        assert_eq!(std::fs::read(planted.unwrap()).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read(&part).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn overwrite_refuses_and_names_a_substituted_backup() {
        let dir = temp_dir("backup-swapped");
        let part = dir.join("part");
        let target = dir.join("target");
        let saved = dir.join("saved-old");
        std::fs::write(&part, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let mut planted = None;
        let error = publish_with_hooks(
            &part,
            &target,
            |_| {},
            |_| {
                let backup = std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".tn-backup-")
                    })
                    .unwrap();
                std::fs::rename(&backup, &saved).unwrap();
                std::fs::write(&backup, b"foreign").unwrap();
                planted = Some(backup);
            },
        )
        .unwrap_err();
        let backup = planted.unwrap();
        assert!(error.wire().contains(&backup.display().to_string()));
        assert_eq!(std::fs::read(&backup).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"old");
        assert!(!target.exists());
        assert_eq!(std::fs::read(&part).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn overwrite_report_keeps_nothing_beside_the_file_on_success() {
        let dir = temp_dir("overwrite-report-backup");
        let source_dir = dir.join("source");
        let target_dir = dir.join("target");
        std::fs::create_dir(&source_dir).unwrap();
        std::fs::create_dir(&target_dir).unwrap();
        let source = source_dir.join("file");
        let target = target_dir.join("file");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let report = copy(
            &[source],
            &target_dir,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
        )
        .unwrap();
        assert!(report.error.is_none(), "замена: {report:?}");
        assert!(report.overwritten.contains(&target));
        // Успех не оставляет рядом ни резерва, ни временного имени: прежняя версия заменена,
        // и её больше нет — так же, как у любой записи «заменить».
        let leftovers: Vec<String> = std::fs::read_dir(&target_dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "рядом с файлом пусто: {leftovers:?}");
        assert!(report.notes.is_empty(), "{:?}", report.notes);
        assert_eq!(std::fs::read(target).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_planted_after_the_old_target_was_backed_up_is_not_overwritten() {
        let dir = temp_dir("backup-foreign-file");
        let part = dir.join(".tn-part-test");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"new copy").expect("часть");
        std::fs::write(&target, b"old target").expect("назначение");
        let error = publish_with(&part, &target, |path| {
            std::fs::write(path, b"someone else's file").expect("новая запись");
        })
        .expect_err("чужую запись нельзя заменить");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .expect("каталог")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".tn-backup-")
            })
            .collect();
        assert_eq!(backups.len(), 1, "резерв назван: {error:?}");
        assert!(error.wire().contains(&backups[0].display().to_string()));
        assert_eq!(
            std::fs::read(&backups[0]).expect("старая версия"),
            b"old target"
        );
        assert_eq!(
            std::fs::read(&target).expect("чужая запись"),
            b"someone else's file"
        );
        assert_eq!(std::fs::read(&part).expect("новая копия"), b"new copy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_copy_reports_the_created_tree_if_the_source_disappears_after_copying() {
        struct MoveSourceOnPublication {
            source: PathBuf,
            saved: PathBuf,
        }
        impl Control for MoveSourceOnPublication {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_file(&self) {
                std::fs::rename(&self.source, &self.saved).expect("источник переехал после копии");
            }
        }
        let dir = temp_dir("directory-permission-report");
        let source = dir.join("source");
        let saved = dir.join("source-saved");
        let destination = dir.join("destination");
        std::fs::create_dir(&source).expect("источник");
        std::fs::create_dir(&destination).expect("назначение");
        std::fs::write(source.join("file"), b"data").expect("файл");
        let control = MoveSourceOnPublication {
            source: source.clone(),
            saved: saved.clone(),
        };
        let report =
            copy(&[source], &destination, ConflictPolicy::Ask, &control).expect("частичный отчёт");
        assert!(report.error.is_some(), "ошибка названа: {report:?}");
        assert!(
            report.created.contains(&destination.join("source")),
            "копия названа: {report:?}"
        );
        assert_eq!(
            std::fs::read(destination.join("source/file")).expect("копия"),
            b"data"
        );
        assert_eq!(
            std::fs::read(saved.join("file")).expect("исходный файл"),
            b"data"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_move_stopped_after_overwrite_reports_a_replacement_not_a_creation() {
        struct ChangeSourceOnPublication {
            source: PathBuf,
        }
        impl Control for ChangeSourceOnPublication {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_file(&self) {
                std::fs::write(&self.source, b"new and different source contents")
                    .expect("подмена источника");
            }
        }
        let dir = temp_dir("move-partial-overwrite");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).expect("источник");
        std::fs::create_dir_all(&right).expect("назначение");
        let source = left.join("data");
        let target = right.join("data");
        std::fs::write(&source, b"old source").expect("источник");
        std::fs::write(&target, b"old destination").expect("назначение");
        let control = ChangeSourceOnPublication {
            source: source.clone(),
        };
        let report = move_with(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &control,
            VerifyMode::Off,
        )
        .expect("частичный отчёт");
        assert!(report.error.is_some(), "отказ назван: {report:?}");
        assert!(
            report.overwritten.contains(&target),
            "замена названа: {report:?}"
        );
        assert!(
            !report.created.contains(&target),
            "не выдаём замену за создание: {report:?}"
        );
        assert_eq!(
            std::fs::read(&source).expect("источник сохранён"),
            b"new and different source contents"
        );
        assert_eq!(std::fs::read(&target).expect("копия"), b"old source");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_publication_names_the_remaining_part_in_the_report() {
        struct ReplaceTargetWithDirectory {
            target: PathBuf,
            done: std::sync::atomic::AtomicBool,
        }
        impl Control for ReplaceTargetWithDirectory {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::remove_file(&self.target).expect("убрать старое назначение");
                    std::fs::create_dir(&self.target).expect("новый каталог");
                    std::fs::write(self.target.join("foreign"), b"untouched")
                        .expect("чужое содержимое");
                }
            }
        }
        let dir = temp_dir("failed-publish-report");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).expect("источник");
        std::fs::create_dir(&right).expect("назначение");
        let source = left.join("source");
        let target = right.join("source");
        std::fs::write(&source, b"copied bytes").expect("источник");
        std::fs::write(&target, b"old").expect("назначение");
        let control = ReplaceTargetWithDirectory {
            target: target.clone(),
            done: std::sync::atomic::AtomicBool::new(false),
        };
        let report = copy(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &control,
        )
        .expect("частичный отчёт");
        let error = report.error.as_ref().expect("не заменяем каталог файлом");
        assert_eq!(report.parts_left.len(), 1, "остаток назван: {report:?}");
        assert_eq!(
            std::fs::read(&report.parts_left[0]).expect("часть"),
            b"copied bytes"
        );
        assert!(
            report
                .summary()
                .unwrap_or_default()
                .contains(&report.parts_left[0].display().to_string())
        );
        // Каталог, подменивший назначение, не сдвигается с места: публикация отказывается
        // раньше, чем трогает его, и чужое содержимое остаётся под своим именем. Отчёт при этом
        // называет и отказ, и неприкосновенный каталог.
        assert!(
            error.wire().contains(&target.display().to_string()),
            "{error:?}"
        );
        assert_eq!(
            std::fs::read(target.join("foreign")).expect("каталог цел"),
            b"untouched"
        );
        assert_eq!(
            std::fs::read(&source).expect("источник цел"),
            b"copied bytes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// если замена не удалась **и** вернуть старую версию не вышло, путь резерва
    /// называется в ошибке — «старое цело» не превращается в «старое спрятано».
    #[test]
    fn a_backup_that_cannot_be_put_back_is_named_in_the_error() {
        let dir = temp_dir("backup-return");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"new").expect("временное имя");
        std::fs::write(&target, b"old").expect("старая версия");

        // Оба `rename` не выйдут: под финальным именем окажется каталог, и старую версию туда не
        // положить тоже.
        let outcome = publish_with(&part, &target, |target| {
            std::fs::create_dir(target).expect("каталог под именем");
        });

        let Err(error) = outcome else {
            panic!("ожидали отказ, получили {outcome:?}");
        };
        let text = error.wire();
        assert!(
            text.contains(".tn-backup-"),
            "резерв назван по имени: {text}"
        );
        assert!(
            std::fs::read_dir(&dir)
                .expect("каталог")
                .flatten()
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".tn-backup-")),
            "старая версия правда на диске"
        );
    }

    /// Перезапись сохраняет резерв под `.tn-backup-*`, а не под `.tn-part-*`: «Убрать остатки»
    /// не должен видеть в старой версии недописанную копию (аудит 011, 3.5).
    #[test]
    fn overwrite_backup_is_never_listed_as_a_leftover_part() {
        let dir = temp_dir("backup-name");
        let part = dir.join(".tn-part-1-0");
        let target = dir.join("copy.bin");
        std::fs::write(&part, b"new").expect("временное имя");
        std::fs::write(&target, b"old").expect("старая версия");

        publish(&part, &target).expect("перезаписано");

        assert_eq!(std::fs::read(&target).expect("байты"), b"new");
        assert!(
            leftover_parts(&dir).is_empty(),
            "резерв не считается недописанной частью"
        );
        let backup = backup_path(&dir);
        let named = backup
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        assert!(named.starts_with(".tn-backup-"), "{named}");
    }

    /// Атомарный перенос каталога не затирает ни пустой, ни непустой чужой каталог.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn directory_atomic_rename_preserves_occupied_names_and_moves_a_free_one() {
        let dir = temp_dir("move-dir");
        let source = dir.join("from");
        std::fs::create_dir(&source).expect("источник");
        std::fs::write(source.join("a.txt"), b"a").expect("файл в источнике");
        let taken = dir.join("taken");
        std::fs::create_dir(&taken).expect("чужой каталог");
        assert_eq!(
            rename_without_overwrite(&source, &taken, true).unwrap(),
            RenameAttempt::Occupied
        );
        std::fs::write(taken.join("foreign"), b"foreign").unwrap();
        assert_eq!(
            rename_without_overwrite(&source, &taken, true).unwrap(),
            RenameAttempt::Occupied
        );
        assert_eq!(std::fs::read(taken.join("foreign")).unwrap(), b"foreign");
        let free = dir.join("to");
        assert_eq!(
            rename_without_overwrite(&source, &free, true).unwrap(),
            RenameAttempt::Renamed
        );
        assert_eq!(std::fs::read(free.join("a.txt")).unwrap(), b"a");
        assert!(!source.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unavailable_atomic_file_rename_never_links_and_unlinks_the_source() {
        let dir = temp_dir("move-file-no-atomic");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"original").unwrap();
        assert_eq!(
            rename_without_overwrite_with(&source, &target, false, None).unwrap(),
            RenameAttempt::NeedsCopy
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert!(
            std::fs::symlink_metadata(&target).is_err(),
            "даже временная ссылка не создана"
        );
        let error = relocate_without_overwrite_with(&source, &target, false, None).unwrap_err();
        assert!(error.wire().contains("нельзя безопасно переименовать"));
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert!(!target.exists());
        std::fs::write(&target, b"foreign").unwrap();
        assert_eq!(
            rename_without_overwrite_with(&source, &target, false, None).unwrap(),
            RenameAttempt::NeedsCopy
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn unavailable_atomic_rename_does_not_move_a_symlink_or_its_target() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("move-symlink-no-atomic");
        let data = dir.join("data");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&data, b"foreign").unwrap();
        symlink(&data, &source).unwrap();
        assert_eq!(
            rename_without_overwrite_with(&source, &target, false, None).unwrap(),
            RenameAttempt::NeedsCopy
        );
        assert_eq!(std::fs::read_link(&source).unwrap(), data);
        assert_eq!(std::fs::read(&data).unwrap(), b"foreign");
        assert!(std::fs::symlink_metadata(&target).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unavailable_atomic_directory_rename_requests_copy_without_touching_anything() {
        let dir = temp_dir("move-dir-fallback");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("data"), b"original").unwrap();
        assert_eq!(
            rename_without_overwrite_with(&source, &target, true, None).unwrap(),
            RenameAttempt::NeedsCopy
        );
        assert_eq!(std::fs::read(source.join("data")).unwrap(), b"original");
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_replace_adapter_preserves_conflict_and_cross_device_outcomes() {
        let dir = temp_dir("rename-adapter-errors");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"foreign").unwrap();
        for is_dir in [false, true] {
            let occupied = || {
                Some(Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "occupied",
                )))
            };
            assert_eq!(
                rename_without_overwrite_with(&source, &target, is_dir, occupied()).unwrap(),
                RenameAttempt::Occupied
            );
            assert!(matches!(
                relocate_without_overwrite_with(&source, &target, is_dir, occupied()),
                Err(FsError::AlreadyExists { .. })
            ));
            let different_volume = Some(Err(std::io::Error::new(
                std::io::ErrorKind::CrossesDevices,
                "cross-device",
            )));
            assert_eq!(
                rename_without_overwrite_with(&source, &target, is_dir, different_volume).unwrap(),
                RenameAttempt::NeedsCopy
            );
        }
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Windows: переименование работает и **не заменяет** занятое имя.
    ///
    /// Эти тесты идут только под Windows: их смысл — поведение `MoveFileExW`, а в песочнице его
    /// нет. Прогон на настоящей Windows обязателен, иначе это «написано», а не «проверено».
    #[cfg(windows)]
    mod windows_no_replace {
        use super::*;

        #[test]
        fn a_rename_moves_the_file_and_refuses_an_occupied_name() {
            let dir = temp_dir("windows-rename-file");
            let source = dir.join("источник.txt");
            let taken = dir.join("занято.txt");
            let free = dir.join("новое.txt");
            std::fs::write(&source, b"source").unwrap();
            std::fs::write(&taken, b"foreign").unwrap();

            let occupied = relocate_without_overwrite(&source, &taken, false);
            assert!(
                matches!(occupied, Err(FsError::AlreadyExists { .. })),
                "{occupied:?}"
            );
            assert_eq!(
                std::fs::read(&source).unwrap(),
                b"source",
                "источник не тронут"
            );
            assert_eq!(
                std::fs::read(&taken).unwrap(),
                b"foreign",
                "чужое имя не заменено"
            );

            relocate_without_overwrite(&source, &free, false).unwrap();
            assert!(!source.exists());
            assert_eq!(std::fs::read(&free).unwrap(), b"source");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_directory_rename_moves_the_tree_and_refuses_an_occupied_name() {
            let dir = temp_dir("windows-rename-dir");
            let source = dir.join("source");
            let taken = dir.join("taken");
            let free = dir.join("free");
            std::fs::create_dir(&source).unwrap();
            std::fs::create_dir(&taken).unwrap();
            std::fs::write(source.join("child"), b"source child").unwrap();
            std::fs::write(taken.join("child"), b"foreign child").unwrap();

            let occupied = relocate_without_overwrite(&source, &taken, true);
            assert!(
                matches!(occupied, Err(FsError::AlreadyExists { .. })),
                "{occupied:?}"
            );
            assert_eq!(
                std::fs::read(source.join("child")).unwrap(),
                b"source child"
            );
            assert_eq!(
                std::fs::read(taken.join("child")).unwrap(),
                b"foreign child"
            );

            relocate_without_overwrite(&source, &free, true).unwrap();
            assert_eq!(std::fs::read(free.join("child")).unwrap(), b"source child");
            assert!(!source.exists());
            let _ = std::fs::remove_dir_all(dir);
        }

        /// Успешный no-replace — итог операции: старый `FileId::Path` не должен отменять его.
        #[test]
        fn successful_no_replace_move_is_not_rejected_for_old_path_snapshot() {
            let dir = temp_dir("windows-checked-move");
            let source = dir.join("source.txt");
            let occupied = dir.join("occupied.txt");
            let target = dir.join("target.txt");
            std::fs::write(&source, b"chosen source").unwrap();
            std::fs::write(&occupied, b"foreign target").unwrap();
            let shot = snapshot(&source).unwrap();

            let collision = checked_move_with(&source, &occupied, &shot, None, &NeverControl, || {
                rename_without_overwrite(&source, &occupied, false)
            })
            .unwrap();
            assert_eq!(collision, CheckedMove::Occupied);
            assert_eq!(std::fs::read(&source).unwrap(), b"chosen source");
            assert_eq!(std::fs::read(&occupied).unwrap(), b"foreign target");

            let moved = checked_move_with(&source, &target, &shot, None, &NeverControl, || {
                rename_without_overwrite(&source, &target, false)
            })
            .unwrap();
            assert_eq!(moved, CheckedMove::Renamed);
            assert!(!source.exists());
            assert_eq!(std::fs::read(&target).unwrap(), b"chosen source");
            let _ = std::fs::remove_dir_all(dir);
        }

        /// F2 на Windows: файл переименовывается, занятое имя — отказ, сосед цел.
        #[test]
        fn in_place_rename_works_and_never_replaces_a_neighbour() {
            let dir = temp_dir("windows-in-place");
            let file = dir.join("file.txt");
            let tree = dir.join("tree");
            std::fs::write(&file, b"original").unwrap();
            std::fs::create_dir(&tree).unwrap();
            std::fs::write(tree.join("child"), b"original child").unwrap();

            let renamed = rename_in_place(&file, "renamed.txt").unwrap();
            assert_eq!(std::fs::read(&renamed).unwrap(), b"original");
            assert!(!file.exists());

            std::fs::write(dir.join("taken.txt"), b"foreign").unwrap();
            let occupied = rename_in_place(&renamed, "taken.txt");
            assert!(
                matches!(occupied, Err(FsError::AlreadyExists { .. })),
                "{occupied:?}"
            );
            assert_eq!(std::fs::read(dir.join("taken.txt")).unwrap(), b"foreign");
            assert_eq!(
                std::fs::read(&renamed).unwrap(),
                b"original",
                "источник на месте"
            );

            let moved_tree = rename_in_place(&tree, "renamed-tree").unwrap();
            assert_eq!(
                std::fs::read(moved_tree.join("child")).unwrap(),
                b"original child"
            );
            let _ = std::fs::remove_dir_all(dir);
        }

        /// Сохранение существующего файла: резерв, публикация, уборка резерва.
        #[test]
        fn saving_over_an_existing_file_goes_through_the_backup() {
            let dir = temp_dir("windows-publish");
            let target = dir.join("file.txt");
            let part = dir.join(".tn-part-test");
            std::fs::write(&target, b"old").unwrap();
            std::fs::write(&part, b"new").unwrap();

            let notes = publish_guarded(&part, &target, None, None).unwrap();
            assert!(
                notes.is_empty(),
                "резерв убран, жаловаться не на что: {notes:?}"
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"new");
            assert!(!part.exists(), "временная часть не осталась");
            let backups: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".tn-backup-")
                })
                .collect();
            assert!(backups.is_empty(), "резервов не осталось: {backups:?}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_nul_inside_a_path_is_refused_before_the_call() {
            use std::os::windows::ffi::OsStringExt;
            let dir = temp_dir("windows-nul");
            let source = dir.join("source");
            let innocent = dir.join("innocent");
            std::fs::write(&source, b"source").unwrap();
            std::fs::write(&innocent, b"foreign").unwrap();
            let malicious = dir.join(std::ffi::OsString::from_wide(&[
                105, 110, 110, 111, 99, 101, 110, 116, 0, 120,
            ]));

            assert_eq!(
                move_atomic_without_replace(&source, &malicious)
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
            assert_eq!(
                move_atomic_without_replace(&malicious, &dir.join("other"))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
            assert_eq!(std::fs::read(&source).unwrap(), b"source");
            assert_eq!(std::fs::read(&innocent).unwrap(), b"foreign");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn move_error_after_remote_effect_is_not_reported_as_no_change() {
        let dir = temp_dir("move-uncertain-error");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"chosen").unwrap();
        let shot = snapshot(&source).unwrap();
        let outcome = checked_move_with(&source, &target, &shot, None, &NeverControl, || {
            std::fs::rename(&source, &target).unwrap();
            Err(FsError::Io {
                path: Some(source.clone()),
                message: "simulated remote error".into(),
            })
        })
        .unwrap();
        let CheckedMove::Uncertain(Some(reason)) = outcome else {
            panic!("эффект неизвестен");
        };
        let message = uncertain_rename_error(&source, &target, Some(&reason)).wire();
        assert!(message.contains("simulated remote error"));
        assert!(message.contains(&source.display().to_string()));
        assert!(message.contains(&target.display().to_string()));
        assert_eq!(std::fs::read(&target).unwrap(), b"chosen");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reservation_error_does_not_claim_the_destination_was_untouched() {
        let dir = temp_dir("reservation-uncertain-error");
        let target = dir.join("target");
        let part = dir.join("part");
        std::fs::write(&target, b"original").unwrap();
        std::fs::write(&part, b"copy").unwrap();
        let error = publish_with_rename(
            &part,
            &target,
            |_| {},
            |_| panic!("не продолжать"),
            |source, backup| {
                std::fs::rename(source, backup).unwrap();
                Some(Err(std::io::Error::other("simulated remote error")))
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("результат может быть неизвестен"));
        assert!(error.wire().contains(&target.display().to_string()));
        assert_eq!(std::fs::read(&part).unwrap(), b"copy");
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_substitution_during_atomic_move_is_reported_as_uncertain() {
        let dir = temp_dir("move-source-substitution");
        let source = dir.join("source");
        let saved = dir.join("saved");
        let target = dir.join("target");
        std::fs::write(&source, b"chosen").unwrap();
        let shot = snapshot(&source).unwrap();
        let outcome = checked_move_with(&source, &target, &shot, None, &NeverControl, || {
            std::fs::rename(&source, &saved).unwrap();
            std::fs::write(&source, b"foreign").unwrap();
            rename_without_overwrite(&source, &target, false)
        })
        .unwrap();
        assert_eq!(outcome, CheckedMove::Uncertain(None));
        assert!(!source.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"chosen");
        let error = uncertain_rename_error(&source, &target, None).wire();
        assert!(error.contains(&source.display().to_string()));
        assert!(error.contains(&target.display().to_string()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn changed_confirmed_child_during_move_is_not_reported_as_complete() {
        let dir = temp_dir("move-child-substitution");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("child"), b"original").unwrap();
        let shot = snapshot(&source).unwrap();
        let tree = tree_snapshot(&source).unwrap();
        let outcome = checked_move_with(&source, &target, &shot, Some(&tree), &NeverControl, || {
            std::fs::write(source.join("child"), b"changed during move").unwrap();
            rename_without_overwrite(&source, &target, true)
        })
        .unwrap();
        assert_eq!(outcome, CheckedMove::Uncertain(None));
        assert_eq!(
            std::fs::read(target.join("child")).unwrap(),
            b"changed during move"
        );
        assert!(!source.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn moving_a_directory_to_a_free_name_preserves_its_data() {
        let dir = temp_dir("move-dir-free");
        let source = dir.join("source");
        let destination = dir.join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        std::fs::write(source.join("file"), b"original").unwrap();
        let result = move_entries(
            std::slice::from_ref(&source),
            &destination,
            ConflictPolicy::Ask,
            &CancelToken::new(),
        )
        .expect("отчёт");
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(
            std::fs::read(destination.join("source/file")).unwrap(),
            b"original"
        );
        assert!(!source.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_confirmed_target_missing_before_copy_is_created_without_replacement() {
        let dir = temp_dir("missing-confirmed-copy");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        std::fs::remove_file(&target).unwrap();
        let report = copy_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            Some(&seen),
        )
        .expect("копия");
        assert!(
            report.error.is_none() && report.pending.is_none(),
            "{report:?}"
        );
        assert!(
            report.created.contains(&target),
            "создание названо: {report:?}"
        );
        assert!(
            report.overwritten.is_empty(),
            "не выдаём создание за замену"
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert_eq!(std::fs::read(&target).unwrap(), b"source");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_confirmed_target_missing_before_move_does_not_block_it() {
        let dir = temp_dir("missing-confirmed-move");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        std::fs::remove_file(&target).unwrap();
        let report = move_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            Some(&seen),
        )
        .expect("перенос");
        assert!(
            report.error.is_none() && report.pending.is_none(),
            "{report:?}"
        );
        assert!(report.moved.contains(&(source.clone(), target.clone())));
        assert!(report.overwritten.is_empty());
        assert!(!source.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"source");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_target_after_the_confirmed_one_disappeared_is_not_replaced() {
        struct PlantTarget {
            path: PathBuf,
            done: AtomicBool,
        }
        impl Control for PlantTarget {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::write(&self.path, b"foreign").unwrap();
                }
            }
        }
        let dir = temp_dir("missing-confirmed-new-target");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        std::fs::remove_file(&target).unwrap();
        let control = PlantTarget {
            path: target.clone(),
            done: AtomicBool::new(false),
        };
        let outcome = copy_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &control,
            Some(&seen),
        );
        match outcome {
            Err(FsError::AlreadyExists { .. }) => {}
            Ok(report) => {
                assert!(
                    matches!(report.error, Some(FsError::AlreadyExists { .. })),
                    "{report:?}"
                );
                assert!(
                    !report.parts_left.is_empty(),
                    "часть не потеряна: {report:?}"
                );
            }
            other => panic!("ожидали конфликт: {other:?}"),
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn target_that_disappears_during_copy_still_stops_for_now() {
        struct RemoveDuringCopy {
            path: PathBuf,
            done: AtomicBool,
        }
        impl Control for RemoveDuringCopy {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::remove_file(&self.path).unwrap();
                }
            }
        }
        let dir = temp_dir("confirmed-disappears-during-copy");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        let control = RemoveDuringCopy {
            path: target.clone(),
            done: AtomicBool::new(false),
        };
        let outcome = copy_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &control,
            Some(&seen),
        );
        let report = outcome.expect("готовая часть остаётся и называется");
        assert!(
            matches!(report.error, Some(FsError::ElementChanged { .. })),
            "{report:?}"
        );
        assert_eq!(report.parts_left.len(), 1);
        assert_eq!(std::fs::read(&report.parts_left[0]).unwrap(), b"source");
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_confirmed_target_does_not_stop_other_files_in_the_batch() {
        let dir = temp_dir("missing-confirmed-batch");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let first = left.join("first");
        let second = left.join("second");
        let first_target = right.join("first");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        std::fs::write(&first_target, b"old").unwrap();
        let seen = snapshot(&first_target).unwrap();
        std::fs::remove_file(&first_target).unwrap();
        let report = copy_seen(
            &[first, second],
            &right,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            Some(&seen),
        )
        .expect("пакет");
        assert!(
            report.error.is_none() && report.pending.is_none(),
            "{report:?}"
        );
        assert_eq!(std::fs::read(&first_target).unwrap(), b"first");
        assert_eq!(std::fs::read(right.join("second")).unwrap(), b"second");
        assert_eq!(report.created.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_directory_after_the_confirmed_one_disappeared_requires_a_new_answer() {
        let dir = temp_dir("missing-confirmed-new-dir");
        let source = dir.join("left/tree");
        let destination = dir.join("right");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(source.join("ours"), b"ours").unwrap();
        let target = destination.join("tree");
        std::fs::create_dir(&target).unwrap();
        let seen = snapshot(&target).unwrap();
        std::fs::remove_dir(&target).unwrap();
        let mut outer = OpReport::default();
        let report = one_entry_hooked(
            &source,
            &destination,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            false,
            Some(&seen),
            &mut outer,
            None,
            &|| {},
            &|| {
                std::fs::create_dir(&target).unwrap();
                std::fs::write(target.join("foreign"), b"foreign").unwrap();
            },
            VerifyMode::Off,
        )
        .expect("вопрос");
        assert!(report.pending.is_some(), "нужен новый ответ: {report:?}");
        assert_eq!(std::fs::read(target.join("foreign")).unwrap(), b"foreign");
        assert!(!target.join("ours").exists());
        assert_eq!(std::fs::read(source.join("ours")).unwrap(), b"ours");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_after_confirmation_is_not_mistaken_for_an_empty_name() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("missing-confirmed-link");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        let source = left.join("file");
        let target = right.join("file");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&target, b"old").unwrap();
        let seen = snapshot(&target).unwrap();
        std::fs::remove_file(&target).unwrap();
        symlink("missing-target", &target).unwrap();
        let result = move_seen(
            &[source.clone()],
            &right,
            ConflictPolicy::Overwrite,
            &CancelToken::new(),
            Some(&seen),
        );
        assert!(result.is_err(), "подмена назначения запрещена: {result:?}");
        assert_eq!(
            std::fs::read_link(&target).unwrap(),
            PathBuf::from("missing-target")
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"source");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn renaming_onto_an_existing_hard_link_preserves_both_names() {
        let dir = temp_dir("rename-hard-link");
        let source = dir.join("source");
        let target = dir.join("target");
        std::fs::write(&source, b"original").unwrap();
        std::fs::hard_link(&source, &target).unwrap();
        assert!(matches!(
            rename_in_place(&source, "target"),
            Err(FsError::AlreadyExists { .. })
        ));
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
        let _ = std::fs::remove_dir_all(dir);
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
        assert_eq!(
            bytes, b"caf\xe9 (2).txt",
            "байты имени сохранены: {bytes:?}"
        );
        assert!(!unique.exists(), "имя свободно");
    }

    /// укорачивание имени не рвёт знак посередине. На Unix предел — 255 байт,
    /// на Windows — 255 единиц UTF-16; проверяется тот предел, который действует на платформе.
    #[test]
    fn shortening_a_long_name_cuts_whole_characters_not_bytes() {
        let dir = temp_dir("unique-utf8");
        // 83 трёхбайтовых знака = 249 байт, плюс «.txt» — 253: имя создаётся, но с « (2)» стало бы
        // 257 при пределе 255, поэтому стебель укорачивается по знаку и последним остаётся «中».
        // В Windows те же 170 единиц UTF-16 далеки от предела, и имя не укорачивается — это
        // проверка того, что предел платформы не перепутан с байтовым.
        let stem = "中".repeat(83);
        let name = format!("{stem}.txt");
        std::fs::write(dir.join(&name), b"x").expect("длинный файл");

        let unique = unique_path(&dir, std::ffi::OsStr::new(&name)).expect("свободное имя");
        // Проверка без Unix-API: имя обязано остаться строкой. Половина знака сделала бы его
        // не-UTF-8, и `to_str` вернул бы `None` — тогда тест падает здесь, а не молча.
        let text = unique
            .file_name()
            .expect("имя")
            .to_str()
            .expect("имя осталось UTF-8, а не половиной знака");
        let bytes = text.as_bytes();
        let used = if cfg!(windows) {
            text.encode_utf16().count()
        } else {
            bytes.len()
        };
        let unit = if cfg!(windows) {
            "единиц UTF-16"
        } else {
            "байт"
        };
        assert!(used <= 255, "имя влезает в предел ФС: {used} {unit}");
        assert!(
            bytes.ends_with(b" (2).txt") || bytes.ends_with(b" (3).txt"),
            "суффикс на месте: {bytes:?}"
        );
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

        assert!(
            same_size(&shot, &dir.join("d")),
            "каталог на месте — совпало"
        );
        assert!(
            !same_size(&shot, &dir.join("f")),
            "файл вместо каталога — не совпало"
        );
        assert!(
            !same_size(&shot, &dir.join("missing")),
            "нет цели — не совпало"
        );
    }

    /// `std::fs::rename` заменяет файл молча, поэтому «без замены» — отдельный путь.
    /// Окно гонки в тесте не воспроизвести, поэтому проверяется сам приём, а не проверка перед ним.
    #[test]
    fn relocate_without_overwrite_never_replaces_a_foreign_file() {
        let dir = temp_dir("relocate");
        let source = dir.join("a");
        std::fs::write(&source, b"mine").expect("файл");
        let taken = dir.join("b");
        std::fs::write(&taken, b"foreign").expect("файл");
        let error = relocate_without_overwrite(&source, &taken, false)
            .expect_err("занятое имя не заменяется");
        assert!(matches!(error, FsError::AlreadyExists { .. }), "{error:?}");
        assert_eq!(std::fs::read(&taken).expect("чужой файл"), b"foreign");
        assert_eq!(std::fs::read(&source).expect("источник"), b"mine");

        let free = dir.join("c");
        relocate_without_overwrite(&source, &free, false).expect("свободное имя");
        assert_eq!(std::fs::read(&free).expect("перенесён"), b"mine");
        assert!(!source.exists(), "источник снят");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Снимок дерева: что именно лежит по пути — с идентичностью, размером и временем каждого элемента.
/// Нужен сверке источника перед переносом в корзину, удалением и копирующим переносом.
pub(crate) fn tree_of(root: &Path) -> Result<Vec<Snapshot>, FsError> {
    tree_snapshot(root)
}

/// Предел снимка дерева: сверка обходит дерево целиком, и без потолка
/// глубокое дерево упиралось в рекурсию, а широкое — в память и в зависание
/// подтверждения (R5). Превышение — явная ошибка: неполный снимок сверкой
/// не притворяется.
const TREE_SNAPSHOT_LIMIT: usize = 100_000;

struct NeverControl;

impl Control for NeverControl {
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn tree_snapshot(root: &Path) -> Result<Vec<Snapshot>, FsError> {
    tree_snapshot_with(root, &NeverControl, TREE_SNAPSHOT_LIMIT)
}

/// Итеративный обход стеком в том же порядке, что рекурсия (предварительный
/// обход, дети по возрастанию): сравнение снимков у вызывающих не меняется.
fn tree_snapshot_with(
    root: &Path,
    control: &dyn Control,
    limit: usize,
) -> Result<Vec<Snapshot>, FsError> {
    let mut result = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if result.len() % 1024 == 1023 && control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let shot = snapshot(&path)?;
        let is_dir = shot.is_dir && !shot.is_symlink;
        result.push(shot);
        if result.len() > limit {
            return Err(FsError::Io {
                path: Some(root.to_path_buf()),
                message: format!(
                    "дерево больше {limit} записей: снимок остановлен, сверка не выполнена"
                ),
            });
        }
        if is_dir {
            let mut children: Vec<PathBuf> = std::fs::read_dir(&path)
                .map_err(|e| FsError::from_io(&e, &path))?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<Result<_, _>>()
                .map_err(|e| FsError::from_io(&e, &path))?;
            children.sort();
            stack.extend(children.into_iter().rev());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod identity_tests {
    use super::{FileId, NeverControl, Snapshot, VerifyMode, tree_snapshot_with};
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    struct AlwaysCancel;

    impl super::Control for AlwaysCancel {
        fn is_cancelled(&self) -> bool {
            true
        }
    }

    #[test]
    fn tree_snapshot_is_iterative_bounded_and_cancellable() {
        let dir = std::env::temp_dir().join(format!("tn-tree-snap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Глубокая цепочка: рекурсия на такой глубине не нужна — обход стеком.
        let mut deep = dir.clone();
        for index in 0..300 {
            deep = deep.join(format!("d{index}"));
        }
        std::fs::create_dir_all(&deep).expect("глубокое дерево");
        std::fs::write(deep.join("leaf"), b"x").expect("лист");
        let tree = tree_snapshot_with(&dir, &NeverControl, 10_000).expect("глубокий снимок");
        assert_eq!(tree.len(), 302, "корень + 300 каталогов + лист: {}", tree.len());

        // Предел записей: явная ошибка, а не молча обрезанный снимок.
        let refused = tree_snapshot_with(&dir, &NeverControl, 10);
        assert!(refused.is_err(), "сверх предела — отказ: {refused:?}");

        // Отмена: контроль опрашивается по ходу обхода.
        let flat = dir.join("flat");
        std::fs::create_dir(&flat).expect("плоский каталог");
        for index in 0..1100 {
            std::fs::write(flat.join(format!("f{index}")), b"x").expect("файл");
        }
        let canceled = tree_snapshot_with(&flat, &AlwaysCancel, 100_000);
        assert!(
            matches!(canceled, Err(crate::error::FsError::Canceled)),
            "отмена посреди обхода: {canceled:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_confirmed_copy_honours_cancellation_in_its_tree_recheck() {
        // Сверка дерева источника с подтверждённым снимком идёт с тем же
        // контролем, что и сама копия: отмена посреди сверки останавливает
        // перенос до создания назначения (R5-остаток).
        let dir = std::env::temp_dir().join(format!("tn-tree-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).expect("источник");
        for index in 0..1100 {
            std::fs::write(source.join(format!("f{index}")), b"x").expect("файл");
        }
        let given = super::confirm(&source).expect("подтверждение выбора");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).expect("назначение");
        let mut report = super::OpReport::default();
        let outcome = super::one_entry_hooked(
            &source,
            &dest,
            super::ConflictPolicy::Ask,
            &AlwaysCancel,
            false,
            None,
            &mut report,
            Some(&given),
            &|| {},
            &|| {},
            super::VerifyMode::Off,
        );
        assert!(
            matches!(outcome, Err(crate::error::FsError::Canceled)),
            "отмена в сверке дерева обязана остановить перенос"
        );
        assert!(
            !dest.join("source").exists(),
            "назначение не создано после отмены сверки"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn shot(created: Option<SystemTime>) -> Snapshot {
        let stamp = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        Snapshot {
            path: PathBuf::from("/same/name.txt"),
            is_dir: false,
            is_symlink: false,
            size: 13,
            id: FileId::Path(PathBuf::from("/same/name.txt")),
            modified: Some(stamp),
            created,
        }
    }

    #[test]
    fn a_changed_file_type_is_not_the_same_element_even_if_metadata_matches() {
        let file = shot(None);
        let mut other = file.clone();
        other.is_symlink = true;
        assert!(!file.same_element(&other), "ссылка не тот же файл");
        other.is_symlink = false;
        other.is_dir = true;
        assert!(!file.same_element(&other), "каталог не тот же файл");
    }

    /// на Windows идентичность — путь, поэтому подмена с теми же размером и временем
    /// изменения проходила сверку. Время рождения её различает, когда ФС его отдаёт.
    #[test]
    fn a_new_birth_time_is_a_different_element() {
        let old = shot(Some(SystemTime::UNIX_EPOCH));
        let new = shot(Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5)));
        assert!(
            !old.same_element(&new),
            "другое время рождения — другой элемент"
        );
    }

    /// Тот же файл, снятый дважды, — тот же элемент, и отсутствие времени рождения не мешает.
    #[test]
    fn the_same_file_is_the_same_element_with_or_without_a_birth_time() {
        let stamp = Some(SystemTime::UNIX_EPOCH);
        assert!(shot(stamp).same_element(&shot(stamp)));
        assert!(shot(None).same_element(&shot(None)));
    }

    /// **Перебор режима проверки по кругу**: четыре шага возвращают к `off`.
    ///
    /// Правило одно и проверяется целиком: порядок — цена проверки, обратный проход
    /// возможен (круга хватает), и `next` не теряет режим, который поставили дверью
    /// `verify` словом. Если круг когда-нибудь разорвётся, клавиша из окна начнёт
    /// молча застревать на одном режиме.
    #[test]
    fn the_verify_modes_walk_a_full_circle() {
        let start = VerifyMode::Off;
        let steps = [
            start.next(),
            start.next().next(),
            start.next().next().next(),
        ];
        assert_eq!(steps[0], VerifyMode::Size);
        assert_eq!(steps[1], VerifyMode::SizeCrc32);
        assert_eq!(steps[2], VerifyMode::SizeSha256);
        assert_eq!(
            steps[2].next(),
            VerifyMode::Off,
            "четвёртый шаг возвращает к выключенной проверке"
        );
        // Каждая ступень названа так же, как её зовут дверь и `state`.
        for mode in [start, steps[0], steps[1], steps[2]] {
            assert_eq!(
                VerifyMode::parse(mode.id()),
                Some(mode),
                "id «{}» разбирается обратно в тот же режим",
                mode.id()
            );
        }
    }
}
