//! Снимок каталога и сравнение с ним: что стало с каталогом с прошлого раза.
//!
//! В отличие от вотчера (`DirStamp`), который замечает изменения **сейчас**, снимок живёт на
//! диске и переживает перезапуск: «что изменилось с пятницы» — вопрос, на который вотчер
//! ответить не может, а снимок может.
//!
//! ## Что здесь есть и чего нет
//!
//! Есть: относительные пути, размер, время изменения. Нет: прав и скрытости — иначе пришлось бы
//! спорить, «изменено» ли это от `chmod`, и правила прямо запрещают их класть. Каталоги идут
//! Как «есть/нет», без веса: вес дерева — отдельная задача.
//!
//! ## Чего снимок не умеет — и говорит об этом
//!
//! Переименование он видит как «удалён + добавлен». Это не лень: чтобы отличить переименование,
//! нужен inode (на Windows — идентификатор файла), а это уже слежение за томами и ссылками.
//! Карточка требует **назвать** это в отчёте, а не молчать — так и сделано, строкой `note`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::ops::Control;

/// Предел записей в снимке: 100 000. Больше — снимок сам становится тяжёлым, а сравнение
/// перестаёт укладываться в разумное время. При достижении — `truncated`, а не тишина.
pub const SNAPSHOT_LIMIT: usize = 100_000;

/// Одна запись снимка. Путь **относительный** от корня: снимок должен пережить перенос каталога
/// (иначе абсолютные пути сломаются от одного `mv`, хотя содержимое не менялось).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub path: PathBuf,
    /// `false` — каталог или символическая ссылка: у них размера в снимке нет.
    pub is_file: bool,
    pub size: u64,
    /// Время изменения в миллисекундах от эпохи. `None` — ФС не отдала.
    ///
    /// Числом, а не `SystemTime`: снимок пишется в JSON, а `SystemTime` в JSON не сериализуется
    /// без ручной возни. Миллисекунды — точность, достаточная, чтобы `touch` был виден.
    pub modified_ms: Option<u64>,
}

/// Снимок каталога целиком.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirSnapshot {
    /// Каталог, с которого снято, — как **подсказка** для человека. Сравнение смотрит на
    /// переданный каталог, а не на это поле: снимок, перенесённый на другой путь, должен
    /// сравниваться с тем путём, который выбрал человек.
    pub root: PathBuf,
    /// Когда снят, в секундах от эпохи — для строки отчёта «снято …».
    pub taken_at: u64,
    pub entries: Vec<SnapshotEntry>,
    /// Обход остановился пределом: в снимке не всё, что было.
    pub truncated: bool,
    /// Часть дерева не прочиталась: снимок неполон, и разница может показать ложные изменения.
    pub incomplete: bool,
}

impl DirSnapshot {
    /// Записи по относительному пути — для сравнения и `find`.
    pub fn map(&self) -> BTreeMap<&Path, &SnapshotEntry> {
        self.entries
            .iter()
            .map(|entry| (entry.path.as_path(), entry))
            .collect()
    }
}

/// Сколько байт дерева в снимке (только файлы).
pub fn snapshot_bytes(snapshot: &DirSnapshot) -> u64 {
    snapshot
        .entries
        .iter()
        .filter(|e| e.is_file)
        .map(|e| e.size)
        .sum()
}

/// Снять снимок каталога.
///
/// Обход — свой стек, а не `scan_branch`: нужен предел и отмена на каждой записи, а
/// сортировка нужна только для читаемого файла снимка (её делает `to_json`).
/// Символические ссылки **не разворачиваются**: снимок про то, что лежит в каталоге, а разворот
/// увёл бы в чужое дерево и дал бы дубли.
type DirEntries = Box<dyn Iterator<Item = std::io::Result<std::fs::DirEntry>>>;

pub fn take(root: &Path, now: u64, control: &dyn Control) -> Result<DirSnapshot, FsError> {
    take_with_reader(root, now, control, |directory| {
        std::fs::read_dir(directory).map(|entries| Box::new(entries) as DirEntries)
    })
}

/// Internal seam for deterministic iterator-error coverage. Production always supplies `read_dir`.
fn take_with_reader(
    root: &Path,
    now: u64,
    control: &dyn Control,
    mut read_dir: impl FnMut(&Path) -> std::io::Result<DirEntries>,
) -> Result<DirSnapshot, FsError> {
    let mut snapshot = DirSnapshot {
        root: root.to_path_buf(),
        taken_at: now,
        entries: Vec::new(),
        truncated: false,
        incomplete: false,
    };
    // Проверяем корень отдельно: «нет каталога» — это ошибка, а не пустой снимок.
    let metadata =
        std::fs::symlink_metadata(root).map_err(|error| FsError::from_io(&error, root))?;
    if !metadata.is_dir() {
        // Каталога нет — `NotFound` (путь существует, но это файл — `NotADirectory`).
        return Err(if metadata.is_file() {
            FsError::NotADirectory {
                path: root.to_path_buf(),
            }
        } else {
            FsError::NotFound {
                path: root.to_path_buf(),
            }
        });
    }

    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        if control.is_cancelled() {
            // Отмена — не «пустой каталог»: снимок не отдаём вовсе.
            return Err(FsError::Canceled);
        }
        let reader = match read_dir(&directory) {
            Ok(reader) => reader,
            Err(_) => {
                // Каталог не прочитался: часть дерева останется неизвестной. Это не повод
                // бросить всё — снимок будет неполным, и он это скажет.
                snapshot.incomplete = true;
                continue;
            }
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in reader {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    // Ошибка итерации — неизвестная часть дерева, а не отсутствие записи.
                    snapshot.incomplete = true;
                    continue;
                }
            };
            if control.is_cancelled() {
                return Err(FsError::Canceled);
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                snapshot.incomplete = true;
                continue;
            };
            let relative = match path.strip_prefix(root) {
                Ok(relative) => relative.to_path_buf(),
                Err(_) => continue,
            };
            if kind.is_dir() {
                snapshot.entries.push(SnapshotEntry {
                    path: relative,
                    is_file: false,
                    size: 0,
                    modified_ms: None,
                });
                children.push(path);
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => {
                    snapshot.incomplete = true;
                    continue;
                }
            };
            let is_file = kind.is_file();
            snapshot.entries.push(SnapshotEntry {
                path: relative,
                is_file,
                // У ссылки размер — свой (длина цели в байтах), у каталога — ноль: это не вес.
                size: if is_file { metadata.len() } else { 0 },
                modified_ms: modified_ms(metadata.modified().ok()),
            });
            control.add_file();
            if is_file {
                control.add_bytes(metadata.len());
            }
            if snapshot.entries.len() >= SNAPSHOT_LIMIT {
                snapshot.truncated = true;
                return Ok(snapshot);
            }
        }
        children.sort();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
    Ok(snapshot)
}

/// Что стало с каталогом с прошлого снимка.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffReport {
    /// Что появилось: пути от корня.
    pub added: Vec<PathBuf>,
    /// Что исчезло.
    pub removed: Vec<PathBuf>,
    /// Что изменилось: путь и короткое объяснение («размер», «время», «размер и время»).
    pub modified: Vec<(PathBuf, String)>,
    /// Что не прочиталось при сравнении: разница по этим путям неизвестна.
    pub failed: Vec<(PathBuf, String)>,
    /// Оговорки к отчёту: неполный снимок, предел, переименования.
    pub notes: Vec<String>,
}

impl DiffReport {
    /// Сколько расхождений всего — для строки и для решения «показывать ли экран».
    pub fn changes(&self) -> usize {
        self.added.len() + self.removed.len() + self.modified.len()
    }

    /// Строка итога — одна, как у `OpReport`.
    pub fn summary(&self) -> String {
        let mut text = format!(
            "добавлено: {}, удалено: {}, изменено: {}",
            self.added.len(),
            self.removed.len(),
            self.modified.len()
        );
        if self.changes() == 0 && self.failed.is_empty() && self.notes.is_empty() {
            text.push_str(" · каталог не менялся");
        } else if self.changes() == 0 {
            text.push_str(" · изменения не подтверждены");
        }
        if !self.failed.is_empty() {
            text.push_str(&format!(" · не проверено: {}", self.failed.len()));
        }
        if !self.notes.is_empty() {
            text.push_str(&format!(" · {}", self.notes.join(" · ")));
        }
        text
    }

    /// Строки отчёта: группы, затем итог. Строка-заголовок группы полная, чтобы отчёт
    /// читался и без цвета, и в протоколе.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.added.is_empty() {
            lines.push(format!("добавлено ({})", self.added.len()));
            for path in &self.added {
                lines.push(format!("  + {}", path.display()));
            }
        }
        if !self.removed.is_empty() {
            lines.push(format!("удалено ({})", self.removed.len()));
            for path in &self.removed {
                lines.push(format!("  - {}", path.display()));
            }
        }
        if !self.modified.is_empty() {
            lines.push(format!("изменено ({})", self.modified.len()));
            for (path, why) in &self.modified {
                lines.push(format!("  ~ {} ({why})", path.display()));
            }
        }
        for (path, why) in &self.failed {
            lines.push(format!("  ? {}: {why}", path.display()));
        }
        if lines.is_empty() {
            if self.changes() == 0 && self.failed.is_empty() && self.notes.is_empty() {
                lines.push("каталог не менялся".to_string());
            } else if self.changes() == 0 {
                lines.push("изменения не подтверждены".to_string());
            }
        }
        lines.push(self.summary());
        lines
    }
}

/// Сравнить снимок с тем, что лежит в каталоге **сейчас**.
///
/// Чистая функция от `(снимок, каталог)`: её можно проверить без окна, без очереди и без
/// часов. `verify_content` — вторая линия: у файлов, у которых совпали размер и время,
/// сверяется содержимое (дорого, поэтому только по требованию).
pub fn compare(
    snapshot: &DirSnapshot,
    root: &Path,
    verify_content: bool,
    control: &dyn Control,
) -> DiffReport {
    let mut report = DiffReport::default();
    if snapshot.truncated {
        report.notes.push(format!(
            "снимок обрезан пределом {SNAPSHOT_LIMIT}: разница по остальному не проверялась"
        ));
    }
    if snapshot.incomplete {
        report.notes.push(
            "снимок неполон: часть дерева не прочиталась, возможны ложные изменения".to_string(),
        );
    }

    // Собираем, что есть сейчас: тем же обходом, но без хранения в структуре — сравниваем сразу.
    let mut current: BTreeMap<PathBuf, (bool, u64, Option<u64>)> = BTreeMap::new();
    // Поддеревья (относительные пути), чьё текущее содержимое неизвестно:
    // каталог не прочитался, запись каталога не прочиталась, тип/метаданные
    // записи не прочитались. Старые записи оттуда — не «удалено», а незнание:
    // без этого подавления нечитаемый каталог выглядел бы вычищенным.
    let mut unknown: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        if control.is_cancelled() {
            report.notes.push("сравнение прервано".to_string());
            return report;
        }
        let Ok(reader) = std::fs::read_dir(&directory) else {
            report
                .failed
                .push((directory.clone(), "каталог не прочитан".to_string()));
            if let Ok(relative) = directory.strip_prefix(root) {
                unknown.push(relative.to_path_buf());
            }
            continue;
        };
        let mut entry_error_noted = false;
        for entry in reader {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    // Ошибка записи каталога: какое имя потеряно — неизвестно,
                    // поэтому всё поддерево каталога помечаем неизвестным,
                    // а не молча пропускаем (как `take_with_reader` помечает
                    // неполноту снимка в той же ситуации).
                    if !entry_error_noted {
                        entry_error_noted = true;
                        report.failed.push((
                            directory.clone(),
                            "запись каталога не прочитана".to_string(),
                        ));
                        if let Ok(relative) = directory.strip_prefix(root) {
                            unknown.push(relative.to_path_buf());
                        }
                    }
                    continue;
                }
            };
            if control.is_cancelled() {
                report.notes.push("сравнение прервано".to_string());
                return report;
            }
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                report
                    .failed
                    .push((relative.to_path_buf(), "тип не прочитан".to_string()));
                unknown.push(relative.to_path_buf());
                continue;
            };
            if kind.is_dir() {
                current.insert(relative.to_path_buf(), (false, 0, None));
                stack.push(path);
                continue;
            }
            match entry.metadata() {
                Ok(metadata) => {
                    let is_file = kind.is_file();
                    control.add_file();
                    if is_file {
                        control.add_bytes(metadata.len());
                    }
                    current.insert(
                        relative.to_path_buf(),
                        (
                            is_file,
                            if is_file { metadata.len() } else { 0 },
                            modified_ms(metadata.modified().ok()),
                        ),
                    );
                }
                Err(_) => {
                    report.failed.push((
                        relative.to_path_buf(),
                        "метаданные не прочитаны".to_string(),
                    ));
                    unknown.push(relative.to_path_buf());
                }
            }
        }
    }

    let previous = snapshot.map();
    // Удалено: было в снимке, нет сейчас — и путь не под неизвестным
    // поддеревом: там отсутствия записи мы не знаем, а не констатируем.
    for (path, _) in &previous {
        if !current.contains_key(*path)
            && !unknown.iter().any(|subtree| path.starts_with(subtree))
        {
            report.removed.push(path.to_path_buf());
        }
    }
    // Добавлено и изменено: идём по текущему.
    for (path, (is_file, size, modified)) in &current {
        match previous.get(path.as_path()) {
            None => report.added.push(path.clone()),
            Some(before) => {
                // Каталог против файла по одному пути — это «изменено» и названо словом:
                // человеку важно знать, что там теперь не то, что было.
                if before.is_file != *is_file {
                    report.modified.push((
                        path.clone(),
                        if *is_file {
                            "был каталог, стал файл"
                        } else {
                            "был файл, стал каталог"
                        }
                        .to_string(),
                    ));
                    continue;
                }
                if !*is_file {
                    continue; // каталог есть в обоих — ничего не изменилось
                }
                let size_changed = before.size != *size;
                let time_changed = before.modified_ms != *modified;
                let mut why: Vec<&str> = Vec::new();
                if size_changed {
                    why.push("размер");
                }
                if time_changed {
                    why.push("время");
                }
                let reason = why.join(" и ");
                // Снимок содержит только метаданные, не прежние байты или их digest.
                // Перечитать текущий файл и проверить его размер — не значит сравнить его
                // с прошлым содержимым. Не выдаём это за успешную content-проверку.
                if verify_content && why.is_empty() {
                    report.failed.push((
                        path.clone(),
                        "снимок не содержит контрольную сумму содержимого".to_string(),
                    ));
                    continue;
                }
                if !reason.is_empty() {
                    report.modified.push((path.clone(), reason));
                }
            }
        }
    }
    // Переименование без слежения за inode выглядит как «удалён + добавлен». Это не догадка,
    // а факт о снимке честно назван в отчёте.
    if !report.added.is_empty() && !report.removed.is_empty() {
        report.notes.push(
            "переименование видно как «удалено» и «добавлено»: снимок не следит за inode"
                .to_string(),
        );
    }
    report
}

/// Миллисекунды от эпохи: `None` — времени нет или оно раньше эпохи (бывает у странных ФС).
pub(crate) fn modified_ms(time: Option<std::time::SystemTime>) -> Option<u64> {
    let duration = time?.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(duration.as_millis()).ok()
}

/// Каталог снимков: `config::dir()/snapshots`. Снимок не должен
/// копироваться вместе с данными и уезжать в чужой бэкап — рядом с каталогом он стал бы
/// «файлом, которого не было». Ошибка каталога настроек не подменяется общим temp-путём.
pub fn snapshots_dir() -> Result<PathBuf, FsError> {
    Ok(crate::config::dir()?.join("snapshots"))
}

/// Путь файла снимка по имени. Имя — от человека; всё, что может увести из каталога,
/// заменяется: имя снимка не должно уметь писать куда угодно.
pub fn snapshot_path(name: &str) -> Result<PathBuf, FsError> {
    let safe: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            other => other,
        })
        .collect();
    let safe = safe.trim();
    // `..` и `.` — тоже уход из каталога: снимок не должен уметь называться «..».
    let safe = match safe {
        "" | "." | ".." => "снимок",
        other => other,
    };
    Ok(snapshots_dir()?.join(format!("{safe}.json")))
}

/// Записать снимок: атомарно (`config::write` — временный файл и `rename`), поэтому
/// наполовину записанного снимка не бывает.
pub fn save(path: &Path, snapshot: &DirSnapshot) -> Result<Vec<String>, FsError> {
    crate::config::write(path, &to_json(snapshot))
}

/// Записать новый снимок, не перезаписывая занятое имя: публикация без замены,
/// проигравший гонку получает `AlreadyExists`, а не молча снесённую точку отсчёта.
pub fn save_new(path: &Path, snapshot: &DirSnapshot) -> Result<Vec<String>, FsError> {
    crate::config::write_new(path, &to_json(snapshot))
}

/// Прочитать снимок. `Ok(None)` — файла нет (ещё не снимали), ошибка — файл есть, но битый.
pub fn load(path: &Path) -> Result<Option<DirSnapshot>, String> {
    match crate::config::read(path) {
        Ok(None) => Ok(None),
        Ok(Some(text)) => from_json(&text).map(Some),
        Err(error) => Err(error.to_string()),
    }
}

/// JSON без зависимостей от serde-структур: тот же вид, что у файла запросов, — версия и список.
/// Поля названы по-русски в отчёте, а в файле — по-английски: файл читает машина, отчёт человек.
/// Путь в снимок: валидный UTF-8 — строкой как есть (файлы v1 читаются без
/// изменений), не-UTF-8 на Unix — префикс `\u{1}hex:` и hex байтов, иначе
/// `to_string_lossy` схлопывал разные имена в одну строку с `�` и round-trip
/// врал про added/removed (R15). На Windows `to_str` отказывает лишь на
/// непарных суррогатах, которых в именах ФС не бывает, — там прежний lossy.
#[cfg(unix)]
fn path_to_json(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    match path.to_str() {
        Some(text) => text.to_string(),
        None => {
            let mut out = String::from("\u{1}hex:");
            for byte in path.as_os_str().as_bytes() {
                out.push_str(&format!("{byte:02x}"));
            }
            out
        }
    }
}

#[cfg(not(unix))]
fn path_to_json(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Обратная сторона `path_to_json`. Битый hex — не ошибка: такая строка
/// не могла прийти из нашего кодировщика, читаем её буквально.
#[cfg(unix)]
fn path_from_json(text: &str) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    if let Some(hex) = text.strip_prefix("\u{1}hex:") {
        let bytes: Option<Vec<u8>> = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok())
            .collect();
        if let Some(bytes) = bytes {
            return PathBuf::from(std::ffi::OsStr::from_bytes(&bytes));
        }
    }
    PathBuf::from(text)
}

#[cfg(not(unix))]
fn path_from_json(text: &str) -> PathBuf {
    PathBuf::from(text)
}

pub fn to_json(snapshot: &DirSnapshot) -> String {
    use serde_json::json;
    let entries: Vec<serde_json::Value> = snapshot
        .entries
        .iter()
        .map(|entry| {
            json!({
                "path": path_to_json(&entry.path),
                "file": entry.is_file,
                "size": entry.size,
                "modified": entry.modified_ms,
            })
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&json!({
        "version": 1,
        "root": path_to_json(&snapshot.root),
        "taken_at": snapshot.taken_at,
        "truncated": snapshot.truncated,
        "incomplete": snapshot.incomplete,
        "entries": entries,
    }))
    .unwrap_or_else(|_| "{\"version\":1,\"entries\":[]}".to_string());
    text.push('\n');
    text
}

/// Разобрать снимок. Ошибка — строкой: она поедет в `state` целиком, как у файла запросов.
pub fn from_json(text: &str) -> Result<DirSnapshot, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "снимок без корректной версии".to_string())?;
    if version != 1 {
        return Err(format!("неподдерживаемая версия снимка: {version}"));
    }
    let root = value
        .get("root")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "снимок без корня".to_string())?;
    let taken_at = value
        .get("taken_at")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "снимок без корректного времени".to_string())?;
    let truncated = value
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "снимок без корректного признака обрезки".to_string())?;
    let incomplete = value
        .get("incomplete")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "снимок без корректного признака полноты".to_string())?;
    let entries = value
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "снимок без списка записей".to_string())?;
    let mut out = Vec::with_capacity(entries.len());
    for (index, item) in entries.iter().enumerate() {
        let path = item
            .get("path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("запись {index}: нет корректного пути"))?;
        let is_file = item
            .get("file")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| format!("запись {index}: нет корректного типа"))?;
        let size = item
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("запись {index}: нет корректного размера"))?;
        let modified_ms = match item.get("modified") {
            Some(serde_json::Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .ok_or_else(|| format!("запись {index}: некорректное время изменения"))?,
            ),
            None => return Err(format!("запись {index}: нет времени изменения")),
        };
        out.push(SnapshotEntry {
            path: path_from_json(path),
            is_file,
            size,
            modified_ms,
        });
    }
    Ok(DirSnapshot {
        root: path_from_json(root),
        taken_at,
        entries: out,
        truncated,
        incomplete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NeverCancel;
    impl Control for NeverCancel {
        fn is_cancelled(&self) -> bool {
            false
        }
    }

    fn work_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-snap-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    fn write(path: &Path, size: usize) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("каталог");
        }
        std::fs::write(path, vec![0u8; size]).expect("файл");
    }

    #[test]
    fn a_fresh_snapshot_compared_with_its_own_directory_finds_no_changes() {
        let dir = work_dir("same");
        write(&dir.join("a.bin"), 10);
        write(&dir.join("sub/b.bin"), 20);
        let snapshot = take(&dir, 1000, &NeverCancel).expect("снимок");
        assert_eq!(snapshot.entries.len(), 3, "два файла и один каталог");
        assert!(!snapshot.truncated && !snapshot.incomplete);
        assert_eq!(snapshot_bytes(&snapshot), 30);

        let report = compare(&snapshot, &dir, false, &NeverCancel);
        assert_eq!(report.changes(), 0, "{:?}", report.lines());
        assert!(report.summary().contains("не менялся"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_subdirectory_does_not_report_its_contents_as_removed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = work_dir("unreadable-sub");
        write(&dir.join("sub/file.bin"), 3);
        write(&dir.join("top.bin"), 4);
        let sub = dir.join("sub");
        let snapshot = take(&dir, 1000, &NeverCancel).expect("снимок");

        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).expect("права");
        if std::fs::read_dir(&sub).is_ok() {
            // Права не мешают (root): сценарий невоспроизводим, как в тестах dupes.
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755))
                .expect("права");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let report = compare(&snapshot, &dir, false, &NeverCancel);
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).expect("права");

        assert!(
            report.failed.iter().any(|(path, _)| path == &sub),
            "каталог назван в failed: {:?}",
            report.failed
        );
        assert!(
            !report.removed.contains(&PathBuf::from("sub/file.bin")),
            "непрочитанное — не удалено: {:?}",
            report.removed
        );
        assert!(
            !report.removed.iter().any(|path| path.starts_with("sub")),
            "поддерево целиком не названо удалённым: {:?}",
            report.removed
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_iterator_error_marks_the_snapshot_incomplete() {
        let dir = work_dir("iterator-error");
        write(&dir.join("visible.bin"), 3);
        let actual = std::fs::read_dir(&dir)
            .expect("read directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("directory entries");
        let injected: Vec<std::io::Result<std::fs::DirEntry>> = actual
            .into_iter()
            .map(Ok)
            .chain(std::iter::once(Err(std::io::Error::other(
                "injected iterator error",
            ))))
            .collect();
        let mut root_entries = Some(injected.into_iter());

        let snapshot = take_with_reader(&dir, 1000, &NeverCancel, |directory| {
            if directory == dir {
                Ok(Box::new(root_entries.take().expect("root reader")) as DirEntries)
            } else {
                std::fs::read_dir(directory).map(|entries| Box::new(entries) as DirEntries)
            }
        })
        .expect("partial snapshot is reported, not discarded");

        assert!(snapshot.incomplete, "iterator error means unknown entries");
        assert!(
            !snapshot.truncated,
            "iterator failure is not a budget limit"
        );
        assert!(
            snapshot
                .entries
                .iter()
                .any(|entry| entry.path == Path::new("visible.bin"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_check_refuses_to_claim_success_without_a_saved_digest() {
        let dir = work_dir("content-unverifiable");
        let file = dir.join("same.bin");
        std::fs::write(&file, b"old").expect("исходное содержимое");
        let mut snapshot = take(&dir, 1000, &NeverCancel).expect("снимок без digest");

        // Имитируем файл с теми же размером и временем, но другими байтами. Сам формат
        // снимка хранит только метаданные, поэтому положительное сравнение здесь невозможно.
        std::fs::write(&file, b"new").expect("изменить байты");
        let modified = std::fs::metadata(&file)
            .expect("метаданные")
            .modified()
            .ok();
        snapshot.entries[0].modified_ms = modified_ms(modified);

        let report = compare(&snapshot, &dir, true, &NeverCancel);
        assert_eq!(report.changes(), 0);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, PathBuf::from("same.bin"));
        assert!(report.failed[0].1.contains("контрольную сумму"));
        assert!(report.summary().contains("изменения не подтверждены"));
        assert!(!report.summary().contains("каталог не менялся"));
        assert!(
            report
                .lines()
                .last()
                .is_some_and(|line| line.contains("изменения не подтверждены"))
        );
        assert!(
            !report
                .lines()
                .iter()
                .any(|line| line == "каталог не менялся")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn added_removed_and_modified_are_named_by_group() {
        let dir = work_dir("diff");
        write(&dir.join("keep.bin"), 10);
        write(&dir.join("gone.bin"), 5);
        write(&dir.join("grow.bin"), 5);
        let snapshot = take(&dir, 1000, &NeverCancel).expect("снимок");

        // Меняем каталог: удаляем, добавляем, растим.
        std::fs::remove_file(dir.join("gone.bin")).expect("удалить");
        write(&dir.join("new.bin"), 7);
        std::fs::write(dir.join("grow.bin"), vec![0u8; 99]).expect("перезаписать");

        let report = compare(&snapshot, &dir, false, &NeverCancel);
        assert_eq!(report.added, vec![PathBuf::from("new.bin")]);
        assert_eq!(report.removed, vec![PathBuf::from("gone.bin")]);
        assert_eq!(report.modified.len(), 1);
        assert_eq!(report.modified[0].0, PathBuf::from("grow.bin"));
        assert!(
            report.modified[0].1.contains("размер"),
            "причина названа: {:?}",
            report.modified[0]
        );
        // И оговорка про переименование на месте — названа словами в отчёте.
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("переименование")),
            "{:?}",
            report.notes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_and_a_directory_swapping_places_is_named_not_hidden() {
        let dir = work_dir("swap-kind");
        write(&dir.join("thing"), 10);
        let snapshot = take(&dir, 1000, &NeverCancel).expect("снимок");
        std::fs::remove_file(dir.join("thing")).expect("удалить файл");
        std::fs::create_dir_all(dir.join("thing")).expect("каталог на том же месте");

        let report = compare(&snapshot, &dir, false, &NeverCancel);
        assert_eq!(report.modified.len(), 1);
        assert_eq!(report.modified[0].1, "был файл, стал каталог");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_take_is_an_error_not_an_empty_snapshot() {
        struct CancelNow;
        impl Control for CancelNow {
            fn is_cancelled(&self) -> bool {
                true
            }
        }
        let dir = work_dir("cancel");
        write(&dir.join("a.bin"), 1);
        let result = take(&dir, 1000, &CancelNow);
        assert!(
            matches!(result, Err(FsError::Canceled)),
            "отмена — ошибка, а не «пустой каталог»: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_snapshot_survives_the_file_and_comes_back_the_same() {
        // Снимок живёт на диске: то, что записали, обязано прочитаться тем же.
        let dir = work_dir("json");
        write(&dir.join("a.bin"), 10);
        write(&dir.join("sub/b.bin"), 20);
        let snapshot = take(&dir, 1234, &NeverCancel).expect("снимок");
        let text = to_json(&snapshot);
        let back = from_json(&text).expect("разбор");
        assert_eq!(back, snapshot, "снимок пережил запись и чтение");
        assert_eq!(back.taken_at, 1234);
        assert!(!text.is_empty() && text.ends_with('\n'));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_snapshot_round_trips_non_utf8_names_without_colliding() {
        use std::os::unix::ffi::OsStringExt;
        // Два имени, отличающиеся только невалидными байтами: lossy-кодировка
        // схлопывала их в одну строку, и сравнение видело «без изменений».
        let dir = work_dir("non-utf8");
        for bytes in [b"bad\xffname".as_slice(), b"bad\xfename"] {
            let name = std::ffi::OsString::from_vec(bytes.to_vec());
            write(&dir.join(name), 3);
        }
        let snapshot = take(&dir, 7, &NeverCancel).expect("снимок");
        assert_eq!(snapshot.entries.len(), 2);
        let back = from_json(&to_json(&snapshot)).expect("разбор");
        assert_eq!(back, snapshot, "не-UTF8 имена пережили round-trip");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_snapshot_file_is_an_error_not_an_empty_snapshot() {
        // Битый файл — не «каталог не менялся»: молчание здесь было бы ложью.
        assert!(from_json("{ не json").is_err());
        assert!(from_json(r#"{"version":1}"#).is_err(), "нет корня — ошибка");
        assert!(
            from_json(r#"{"version":1,"root":"/x","entries":[]}"#).is_err(),
            "обязательные поля не подставляются по умолчанию"
        );
        let _ = from_json(
            r#"{"version":1,"root":"/x","taken_at":1,"truncated":false,"incomplete":false,"entries":[]}"#,
        )
        .expect("пустой список с полным набором полей — законный снимок");
    }

    #[test]
    fn a_snapshot_parser_rejects_unknown_version_and_invalid_entry_fields() {
        for text in [
            r#"{"version":2,"root":"/x","taken_at":1,"truncated":false,"incomplete":false,"entries":[]}"#,
            r#"{"version":1,"root":"/x","taken_at":1,"truncated":false,"incomplete":false,"entries":[{"path":"a","size":1,"file":"true","modified":null}]}"#,
            r#"{"version":1,"root":"/x","taken_at":1,"truncated":false,"incomplete":false,"entries":[{"path":"a","size":"1","file":true,"modified":null}]}"#,
            r#"{"version":1,"root":"/x","taken_at":1,"truncated":false,"incomplete":false,"entries":[{"path":"a","size":1,"file":true,"modified":"yesterday"}]}"#,
        ] {
            assert!(from_json(text).is_err(), "принят неверный снимок: {text}");
        }
    }

    #[test]
    fn a_snapshot_name_cannot_escape_its_directory() {
        let base = snapshots_dir().unwrap();
        for evil in ["../../etc/passwd", "a/b", "..", ".", ""] {
            let path = snapshot_path(evil).unwrap();
            assert_eq!(
                path.parent(),
                Some(base.as_path()),
                "имя {evil:?} не должно уводить из каталога снимков: {path:?}"
            );
        }
    }

    #[test]
    fn the_snapshots_live_next_to_the_settings_not_next_to_the_data() {
        // Вилка A: снимок в `config::dir()`, а не рядом с каталогом — иначе он уедет в копию.
        assert_eq!(
            snapshots_dir().unwrap(),
            crate::config::dir().unwrap().join("snapshots")
        );
    }

    #[test]
    fn a_missing_directory_is_an_error_not_an_empty_snapshot() {
        let dir = work_dir("missing");
        let result = take(&dir.join("nope"), 1000, &NeverCancel);
        assert!(result.is_err(), "нет каталога — это не «пусто»");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_paths_are_relative_so_a_moved_directory_still_compares() {
        let dir = work_dir("relative");
        write(&dir.join("sub/deep/a.bin"), 10);
        let snapshot = take(&dir, 1000, &NeverCancel).expect("снимок");
        // В снимке нет абсолютных путей: иначе перенос каталога дал бы «всё удалено и добавлено».
        for entry in &snapshot.entries {
            assert!(
                !entry.path.is_absolute(),
                "путь относительный: {:?}",
                entry.path
            );
        }
        assert!(
            snapshot
                .entries
                .iter()
                .any(|e| e.path == Path::new("sub/deep/a.bin"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
