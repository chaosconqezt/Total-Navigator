//! Быстрое сравнение дерева источника с назначением — рабочая часть сравнения при копировании.
//!
//! Источники — те элементы, что выбраны для копирования (файлы, каталоги, ссылки);
//! каждый сопоставляется с одноимённым элементом в каталоге назначения. Итог —
//! только расхождения: новые, изменённые и те, что есть лишь в назначении. Это не
//! синхронизация: строки «только в назначении» несут информацию, но не участвуют
//! ни в копировании, ни в удалении.
//!
//! Обход переиспользует `dirsnapshot::take`: тот же бюджет записей на корень,
//! та же отмена и те же честные `truncated`/`incomplete`. Быстрый режим решает по
//! размеру и времени изменения; режим по содержимому — побайтно (`compare_files_with`).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::dirsnapshot::{take, DirSnapshot, SnapshotEntry, SNAPSHOT_LIMIT};
use crate::error::FsError;
use crate::ops::Control;

/// Чем сравнивать пары файлов, присутствующие с обеих сторон.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareMode {
    /// Размер и время изменения: не читает содержимое, решает по мете.
    Fast,
    /// Содержимое байт в байт: дороже, зато не верит мете.
    Content,
}

/// Что случилось с элементом при сравнении.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareStatus {
    /// В источнике есть, в назначении нет.
    New,
    /// Есть с обеих сторон, но различается (причина — в `why`).
    Changed,
    /// По одному имени — разное (файл против каталога и т. п.).
    TypeMismatch,
    /// Не удалось проверить: чтение меты или содержимого отказало.
    Failed,
    /// Есть только в назначении. Информационная строка: не копируется и не удаляется.
    DestOnly,
}

/// Одна строка итога сравнения. Пути полные; `rel` — путь от каталога назначения,
/// включая имя корня-источника: по нему оболочка показывает список и находит пару.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareRow {
    pub rel: PathBuf,
    pub status: CompareStatus,
    /// Короткая причина: «размер», «время», «размер и время», «содержимое»,
    /// «цель ссылки», «тип различается» или текст отказа для `Failed`.
    pub why: String,
    pub source: Option<PathBuf>,
    pub target: Option<PathBuf>,
    pub source_size: Option<u64>,
    pub target_size: Option<u64>,
    /// Время изменения назначения в момент сравнения (миллисекунды от эпохи).
    /// `copy_pairs` сверяется с ним перед записью: изменилось после сравнения —
    /// отказ, а не молчаливая перезапись.
    pub target_modified_ms: Option<u64>,
    /// Идентичность назначения в момент сравнения. Те же размер и время у
    /// подменённого файла — не доказательство, что назначение то же.
    pub target_id: Option<crate::ops::FileId>,
}

impl CompareRow {
    /// Изменённая строка доступна только с идентификатором записи назначения.
    pub fn selectable(&self) -> bool {
        match self.status {
            CompareStatus::New => true,
            CompareStatus::Changed => self
                .target_id
                .as_ref()
                .is_some_and(crate::ops::FileId::identifies_entry),
            _ => false,
        }
    }

    /// Строка для экрана и отчёта: путь, статус и размеры с обеих сторон.
    pub fn line(&self) -> String {
        let rel = self.rel.display();
        let size = |value: Option<u64>| match value {
            Some(bytes) => format!("{bytes}"),
            None => "—".to_string(),
        };
        match self.status {
            CompareStatus::New => format!("новый  {rel}  ({})", size(self.source_size)),
            CompareStatus::Changed => format!(
                "изменён ({})  {rel}  ({} → {})",
                self.why,
                size(self.source_size),
                size(self.target_size)
            ),
            CompareStatus::TypeMismatch => format!("тип различается  {rel}"),
            CompareStatus::Failed => format!("не проверено  {rel}: {}", self.why),
            CompareStatus::DestOnly => format!("только в назначении  {rel}"),
        }
    }
}

/// Итог сравнения деревьев.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeCompareReport {
    pub rows: Vec<CompareRow>,
    /// Оговорки: предел записей, нечитаемая часть дерева.
    pub notes: Vec<String>,
}

impl TreeCompareReport {
    /// Сколько строк в каждой группе.
    pub fn count(&self, status: CompareStatus) -> usize {
        self.rows.iter().filter(|row| row.status == status).count()
    }

    /// Строки, выбранные для копирования по отметкам оболочки, — уже пары движку.
    pub fn pairs(&self, checked: &[PathBuf]) -> Vec<crate::ops::CopyPair> {
        // Выбранное индексируем один раз на вызов: линейный `contains` по
        // списку отметок на каждую строку давал стоимость rows × checked.
        let picked: HashSet<&PathBuf> = checked.iter().collect();
        self.rows
            .iter()
            .filter(|row| row.selectable() && picked.contains(&row.rel))
            .filter_map(|row| {
                let expected = match row.status {
                    CompareStatus::New => None,
                    CompareStatus::Changed => Some(crate::ops::PairExpect {
                        size: row.target_size,
                        modified_ms: row.target_modified_ms,
                        id: row.target_id.clone(),
                    }),
                    _ => None,
                };
                Some(crate::ops::CopyPair {
                    source: row.source.clone()?,
                    target: row.target.clone()?,
                    expected,
                })
            })
            .collect()
    }
}

/// Вид элемента по самой записи (ссылка не разворачивается).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Link,
    Other,
}

fn kind_of(path: &Path) -> Result<Option<Kind>, FsError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            let ty = meta.file_type();
            Ok(Some(if ty.is_symlink() {
                Kind::Link
            } else if ty.is_dir() {
                Kind::Dir
            } else if ty.is_file() {
                Kind::File
            } else {
                Kind::Other
            }))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(FsError::from_io(&error, path)),
    }
}

fn modified_ms(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

/// Есть ли потомки у `rel` в карте снимка. Карта упорядочена, потомки идут сразу
/// за своим предком, поэтому достаточно посмотреть на следующую запись.
fn has_descendants(map: &BTreeMap<PathBuf, &SnapshotEntry>, rel: &Path) -> bool {
    match map.range(rel.to_path_buf()..).nth(1) {
        Some((next, _)) => next.starts_with(rel),
        None => false,
    }
}

/// Строка «есть только в источнике» (`New`): размер — только у файла, иначе `None`.
fn new_row(rel: PathBuf, source: PathBuf, target: PathBuf, source_size: Option<u64>) -> CompareRow {
    CompareRow {
        rel,
        status: CompareStatus::New,
        why: String::new(),
        source: Some(source),
        target: Some(target),
        source_size,
        target_size: None,
        target_modified_ms: None,
        target_id: None,
    }
}

/// Строка «есть только в назначении»: источника нет, размер/время — только у файла.
fn dest_only_row(
    rel: PathBuf,
    target: PathBuf,
    size: Option<u64>,
    modified_ms: Option<u64>,
) -> CompareRow {
    CompareRow {
        rel,
        status: CompareStatus::DestOnly,
        why: String::new(),
        source: None,
        target: Some(target),
        source_size: None,
        target_size: size,
        target_modified_ms: modified_ms,
        target_id: None,
    }
}

fn failed_row(rel: PathBuf, why: String) -> CompareRow {
    CompareRow {
        rel,
        status: CompareStatus::Failed,
        why,
        source: None,
        target: None,
        source_size: None,
        target_size: None,
        target_modified_ms: None,
        target_id: None,
    }
}

fn compared_target(path: &Path, kind: Kind) -> Result<crate::ops::Snapshot, FsError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    let same_kind = match kind {
        Kind::File => metadata.is_file(),
        Kind::Link => metadata.file_type().is_symlink(),
        _ => false,
    };
    if !same_kind {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let shot = crate::ops::snapshot_from_metadata(path, &metadata);
    if !shot.id.identifies_entry() {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "не удалось получить идентификатор назначения".to_string(),
        });
    }
    if !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    Ok(shot)
}

fn fast_difference(
    source_size: u64,
    target_size: u64,
    source_ms: Option<u64>,
    target_ms: Option<u64>,
) -> Result<Option<&'static str>, &'static str> {
    let size_diff = source_size != target_size;
    let time_diff = matches!((source_ms, target_ms), (Some(a), Some(b)) if a != b);
    match (size_diff, time_diff) {
        (false, false) if source_ms.is_none() || target_ms.is_none() => {
            Err("время изменения неизвестно")
        }
        (false, false) => Ok(None),
        (true, true) => Ok(Some("размер и время")),
        (true, false) => Ok(Some("размер")),
        (false, true) => Ok(Some("время")),
    }
}

/// `None` — совпали; строка — расхождение или отказ.
fn classify_file_pair(
    rel: PathBuf,
    source: &Path,
    target: &Path,
    source_size: u64,
    source_ms: Option<u64>,
    mode: CompareMode,
    control: &dyn Control,
) -> Result<Option<CompareRow>, FsError> {
    let shot = match compared_target(target, Kind::File) {
        Ok(shot) => shot,
        Err(error) => return Ok(Some(failed_row(rel, error.to_string()))),
    };
    let target_ms = shot
        .modified
        .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64);
    let difference = match mode {
        CompareMode::Fast => match fast_difference(source_size, shot.size, source_ms, target_ms) {
            Ok(difference) => difference,
            Err(why) => return Ok(Some(failed_row(rel, why.to_string()))),
        },
        CompareMode::Content => match crate::compare::compare_files_with(source, target, control) {
            Ok(report) => (!report.same).then_some("содержимое"),
            Err(FsError::Canceled) => return Err(FsError::Canceled),
            Err(error) => return Ok(Some(failed_row(rel, error.to_string()))),
        },
    };
    if !shot.still_same() {
        return Ok(Some(failed_row(
            rel,
            FsError::ElementChanged {
                path: target.to_path_buf(),
            }
            .to_string(),
        )));
    }
    Ok(difference.map(|why| CompareRow {
        rel,
        status: CompareStatus::Changed,
        why: why.to_string(),
        source: Some(source.to_path_buf()),
        target: Some(target.to_path_buf()),
        source_size: Some(source_size),
        target_size: Some(shot.size),
        target_modified_ms: target_ms,
        target_id: Some(shot.id),
    }))
}

/// Пара ссылок: равны, если равны цели.
fn classify_link_pair(rel: PathBuf, source: &Path, target: &Path) -> Option<CompareRow> {
    let shot = match compared_target(target, Kind::Link) {
        Ok(shot) => shot,
        Err(error) => return Some(failed_row(rel, error.to_string())),
    };
    let different = match (std::fs::read_link(source), std::fs::read_link(target)) {
        (Ok(a), Ok(b)) => a != b,
        (Err(error), _) => {
            return Some(failed_row(
                rel,
                FsError::from_io(&error, source).to_string(),
            ));
        }
        (_, Err(error)) => {
            return Some(failed_row(
                rel,
                FsError::from_io(&error, target).to_string(),
            ));
        }
    };
    if !shot.still_same() {
        return Some(failed_row(
            rel,
            FsError::ElementChanged {
                path: target.to_path_buf(),
            }
            .to_string(),
        ));
    }
    different.then_some(CompareRow {
        rel,
        status: CompareStatus::Changed,
        why: "цель ссылки".to_string(),
        source: Some(source.to_path_buf()),
        target: Some(target.to_path_buf()),
        source_size: None,
        target_size: None,
        target_modified_ms: None,
        target_id: Some(shot.id),
    })
}

/// Один источник против одноимённого назначения (файл, ссылка или пустой каталог).
fn classify_single(
    rel: PathBuf,
    source: &Path,
    target: &Path,
    mode: CompareMode,
    control: &dyn Control,
    rows: &mut Vec<CompareRow>,
) -> Result<(), FsError> {
    let src_kind = match kind_of(source) {
        Ok(Some(kind)) => kind,
        Ok(None) => {
            rows.push(failed_row(rel, "источник не найден".to_string()));
            return Ok(());
        }
        Err(error) => {
            rows.push(failed_row(rel, error.to_string()));
            return Ok(());
        }
    };
    let dst_kind = match kind_of(target) {
        Ok(kind) => kind,
        Err(error) => {
            rows.push(failed_row(rel, error.to_string()));
            return Ok(());
        }
    };
    let meta = |path: &Path| std::fs::symlink_metadata(path).ok();
    match (src_kind, dst_kind) {
        (_, None) => {
            // Размер показываем только у файла: у каталога это не вес, у ссылки — длина цели.
            let source_size = match src_kind {
                Kind::File => meta(source).map(|m| m.len()),
                _ => None,
            };
            rows.push(new_row(
                rel,
                source.to_path_buf(),
                target.to_path_buf(),
                source_size,
            ));
        }
        (Kind::Dir, Some(Kind::Dir)) => {}
        (Kind::Link, Some(Kind::Link)) => {
            if let Some(row) = classify_link_pair(rel, source, target) {
                rows.push(row);
            }
        }
        (Kind::File, Some(Kind::File)) => {
            // Тип только что прочитался, а метаданные уже не читаются (файл убрали
            // или закрыли доступ) — пара не проверена. Ноль вместо размера врал бы
            // совпадением с обеих сторон.
            let Some(s_meta) = meta(source).filter(std::fs::Metadata::is_file) else {
                rows.push(failed_row(
                    rel,
                    "метаданные источника не прочитались".to_string(),
                ));
                return Ok(());
            };
            if let Some(row) = classify_file_pair(
                rel,
                source,
                target,
                s_meta.len(),
                modified_ms(&s_meta),
                mode,
                control,
            )? {
                rows.push(row);
            }
        }
        (Kind::Other, _) | (_, Some(Kind::Other)) => {
            rows.push(failed_row(rel, "не файл, не каталог и не ссылка".to_string()));
        }
        _ => rows.push(CompareRow {
            rel,
            status: CompareStatus::TypeMismatch,
            why: "тип различается".to_string(),
            source: Some(source.to_path_buf()),
            target: Some(target.to_path_buf()),
            source_size: meta(source).map(|m| m.len()),
            target_size: meta(target).map(|m| m.len()),
            target_modified_ms: meta(target).and_then(|m| modified_ms(&m)),
            target_id: None,
        }),
    }
    Ok(())
}

/// Сравнить каталог-источник с одноимённым назначением по снимкам обеих сторон.
#[allow(clippy::too_many_arguments)]
fn classify_dir(
    root_name: &std::ffi::OsStr,
    source: &Path,
    target: &Path,
    mode: CompareMode,
    control: &dyn Control,
    report: &mut TreeCompareReport,
) -> Result<(), FsError> {
    // Назначение не каталог — всё дерево одной строкой «тип различается»
    // (или «новый» целиком, если назначения нет: тогда строки дают файлы ниже).
    let dst_kind = kind_of(target)?;
    if dst_kind.is_some() && dst_kind != Some(Kind::Dir) {
        report.rows.push(CompareRow {
            rel: PathBuf::from(root_name),
            status: CompareStatus::TypeMismatch,
            why: "тип различается".to_string(),
            source: Some(source.to_path_buf()),
            target: Some(target.to_path_buf()),
            source_size: None,
            target_size: None,
            target_modified_ms: None,
            target_id: None,
        });
        return Ok(());
    }
    let src_snap = match take(source, 0, control) {
        Ok(snap) => snap,
        Err(FsError::Canceled) => return Err(FsError::Canceled),
        Err(error) => {
            report
                .rows
                .push(failed_row(PathBuf::from(root_name), error.to_string()));
            return Ok(());
        }
    };
    let dst_snap: Option<DirSnapshot> = if dst_kind == Some(Kind::Dir) {
        match take(target, 0, control) {
            Ok(snap) => Some(snap),
            Err(FsError::Canceled) => return Err(FsError::Canceled),
            Err(error) => {
                report
                    .rows
                    .push(failed_row(PathBuf::from(root_name), error.to_string()));
                return Ok(());
            }
        }
    } else {
        None
    };
    if src_snap.truncated {
        report.notes.push(format!(
            "источник «{}» обрезан пределом {SNAPSHOT_LIMIT} записей: сравнение не полное",
            source.display()
        ));
    }
    if src_snap.incomplete {
        report.notes.push(format!(
            "часть источника «{}» не прочиталась: разница по ней неизвестна",
            source.display()
        ));
    }
    if let Some(dst) = &dst_snap {
        if dst.truncated {
            report.notes.push(format!(
                "назначение «{}» обрезано пределом {SNAPSHOT_LIMIT} записей: сравнение не полное",
                target.display()
            ));
        }
        if dst.incomplete {
            report.notes.push(format!(
                "часть назначения «{}» не прочиталась: разница по ней неизвестна",
                target.display()
            ));
        }
    }

    let src_map: BTreeMap<PathBuf, &SnapshotEntry> = src_snap
        .entries
        .iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();
    // Карта назначения: пусто, когда назначения нет вовсе (dst_snap — None).
    let dst_map_owned: BTreeMap<PathBuf, &SnapshotEntry> = match &dst_snap {
        Some(dst) => dst
            .entries
            .iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect(),
        None => BTreeMap::new(),
    };

    let mut keys: Vec<PathBuf> = src_map.keys().cloned().collect();
    keys.extend(dst_map_owned.keys().cloned());
    keys.sort();
    keys.dedup();

    for rel_in_root in keys {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let rel = PathBuf::from(root_name).join(&rel_in_root);
        let src_path = source.join(&rel_in_root);
        let dst_path = target.join(&rel_in_root);
        let src_entry = src_map.get(&rel_in_root);
        let dst_entry = dst_map_owned.get(&rel_in_root);
        match (src_entry, dst_entry) {
            (Some(src), None) => {
                if src.is_file {
                    report.rows.push(new_row(rel, src_path, dst_path, Some(src.size)));
                    continue;
                }
                // Каталог или ссылка: каталог со содержимым строк не даёт (его
                // файлы перечислены отдельно), пустой каталог и ссылка — дают.
                match kind_of(&src_path) {
                    Ok(Some(Kind::Link)) => {
                        report.rows.push(new_row(rel, src_path, dst_path, None))
                    }
                    Ok(Some(Kind::Dir)) if !has_descendants(&src_map, &rel_in_root) => {
                        report.rows.push(new_row(rel, src_path, dst_path, None));
                    }
                    Ok(Some(Kind::Dir)) => {}
                    Ok(None) => report
                        .rows
                        .push(failed_row(rel, "источник не найден".to_string())),
                    Ok(_) => report.rows.push(failed_row(
                        rel,
                        "не файл, не каталог и не ссылка".to_string(),
                    )),
                    Err(error) => report.rows.push(failed_row(rel, error.to_string())),
                }
            }
            (None, Some(dst)) => {
                if dst.is_file {
                    report
                        .rows
                        .push(dest_only_row(rel, dst_path, Some(dst.size), dst.modified_ms));
                    continue;
                }
                match kind_of(&dst_path) {
                    Ok(Some(Kind::Dir)) if !has_descendants(&dst_map_owned, &rel_in_root) => {
                        report
                            .rows
                            .push(dest_only_row(rel, dst_path, None, None));
                    }
                    Ok(Some(Kind::Dir)) => {}
                    Ok(Some(_)) => report.rows.push(dest_only_row(rel, dst_path, None, None)),
                    Ok(None) | Err(_) => {}
                }
            }
            (Some(src), Some(dst)) => {
                if src.is_file && dst.is_file {
                    if let Some(row) = classify_file_pair(
                        rel,
                        &src_path,
                        &dst_path,
                        src.size,
                        src.modified_ms,
                        mode,
                        control,
                    )? {
                        report.rows.push(row);
                    }
                    continue;
                }
                classify_single(rel, &src_path, &dst_path, mode, control, &mut report.rows)?;
            }
            (None, None) => {}
        }
    }
    Ok(())
}

/// Сравнить источники с назначением. Каждый источник сопоставляется с
/// `destination/<имя источника>`. Отмена — `Err(FsError::Canceled)`: итога нет.
pub fn compare_trees(
    sources: &[PathBuf],
    destination: &Path,
    mode: CompareMode,
    control: &dyn Control,
) -> Result<TreeCompareReport, FsError> {
    let mut report = TreeCompareReport::default();
    for source in sources {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let Some(name) = source.file_name() else {
            report.rows.push(failed_row(
                source.clone(),
                "у источника нет имени".to_string(),
            ));
            continue;
        };
        let target = destination.join(name);
        match kind_of(source) {
            Ok(Some(Kind::Dir)) => {
                classify_dir(name, source, &target, mode, control, &mut report)?;
            }
            Ok(Some(_)) => {
                classify_single(
                    PathBuf::from(name),
                    source,
                    &target,
                    mode,
                    control,
                    &mut report.rows,
                )?;
            }
            Ok(None) => {
                report
                    .rows
                    .push(failed_row(PathBuf::from(name), "источник не найден".to_string()));
            }
            Err(error) => {
                report
                    .rows
                    .push(failed_row(PathBuf::from(name), error.to_string()));
            }
        }
    }
    report.rows.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::CancelToken;
    use std::time::SystemTime;

    fn dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-treecompare-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("родитель");
        }
        std::fs::write(path, bytes).expect("файл");
    }

    fn set_mtime(path: &Path, when: SystemTime) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("открыть для времени");
        file.set_times(std::fs::FileTimes::new().set_modified(when))
            .expect("время");
    }

    fn secs(n: u64) -> SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(n)
    }

    fn rows_at<'a>(report: &'a TreeCompareReport, rel: &str) -> Option<&'a CompareRow> {
        report.rows.iter().find(|row| row.rel == PathBuf::from(rel))
    }

    #[test]
    fn fast_mode_does_not_call_unknown_time_equal() {
        assert_eq!(fast_difference(10, 10, Some(5), Some(5)), Ok(None));
        for (s_ms, t_ms) in [(Some(5), None), (None, Some(5)), (None, None)] {
            assert!(
                fast_difference(10, 10, s_ms, t_ms).is_err(),
                "{s_ms:?}/{t_ms:?}"
            );
        }
        assert_eq!(fast_difference(10, 11, Some(5), None), Ok(Some("размер")));
    }

    #[test]
    fn vanished_target_cannot_produce_a_copyable_changed_row() {
        let base = dir("missing-target-id");
        let source = base.join("source");
        let target = base.join("target");
        write(&source, b"new content");
        write(&target, b"old");
        let source_meta = std::fs::symlink_metadata(&source).expect("источник");
        std::fs::remove_file(&target).expect("назначение исчезло после обхода");
        let rel = PathBuf::from("target");
        let row = classify_file_pair(
            rel.clone(),
            &source,
            &target,
            source_meta.len(),
            modified_ms(&source_meta),
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение")
        .expect("отказ виден");
        write(&target, b"new occupant");
        assert_eq!(row.status, CompareStatus::Failed);
        assert!(!row.selectable());
        let mut incomplete = row.clone();
        incomplete.status = CompareStatus::Changed;
        incomplete.source = Some(source);
        incomplete.target = Some(target.clone());
        assert!(!incomplete.selectable());
        assert!(
            TreeCompareReport {
                rows: vec![row, incomplete],
                notes: vec![]
            }
            .pairs(&[rel])
            .is_empty()
        );
        assert_eq!(
            std::fs::read(&target).expect("новое назначение"),
            b"new occupant"
        );
        let _ = std::fs::remove_dir_all(base);
    }
    #[cfg(unix)]
    #[test]
    fn target_swapped_during_content_comparison_is_not_copyable() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Swap {
            target: PathBuf,
            saved: PathBuf,
            when: SystemTime,
            done: AtomicBool,
        }
        impl Control for Swap {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn start_file(&self, _: &Path, _: u64) {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&self.target, &self.saved).expect("прежнее назначение");
                    std::fs::write(&self.target, b"xxxx").expect("подмена");
                    set_mtime(&self.target, self.when);
                }
            }
        }
        let base = dir("content-target-swap");
        let source = base.join("src/a.txt");
        let target = base.join("dst/a.txt");
        let saved = base.join("saved");
        write(&source, b"aaaa");
        write(&target, b"bbbb");
        let when = secs(1_600_000_000);
        set_mtime(&target, when);
        let control = Swap {
            target: target.clone(),
            saved: saved.clone(),
            when,
            done: AtomicBool::new(false),
        };
        let report = compare_trees(&[source], &base.join("dst"), CompareMode::Content, &control)
            .expect("сравнение");
        let row = rows_at(&report, "a.txt").expect("отказ показан");
        assert!(control.done.load(Ordering::SeqCst));
        assert_eq!(row.status, CompareStatus::Failed);
        assert!(!row.selectable());
        assert!(report.pairs(&[PathBuf::from("a.txt")]).is_empty());
        assert_eq!(std::fs::read(target).expect("подмена цела"), b"xxxx");
        assert_eq!(std::fs::read(saved).expect("прежнее цело"), b"bbbb");
        let _ = std::fs::remove_dir_all(base);
    }
    #[test]
    fn new_files_and_empty_dir_are_listed_but_parent_dir_is_not() {
        let base = dir("new");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/a.txt"), b"a");
        write(&src.join("root/sub/b.txt"), b"bb");
        std::fs::create_dir_all(src.join("root/empty")).expect("пустой каталог");
        std::fs::create_dir_all(&dst).expect("назначение");
        let report = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");
        assert_eq!(rows_at(&report, "root/a.txt").expect("a").status, CompareStatus::New);
        assert_eq!(
            rows_at(&report, "root/sub/b.txt").expect("b").status,
            CompareStatus::New
        );
        assert_eq!(
            rows_at(&report, "root/empty").expect("пустой каталог").status,
            CompareStatus::New
        );
        assert!(rows_at(&report, "root/sub").is_none(), "каталог с содержимым не строка");
        assert!(rows_at(&report, "root").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn same_size_and_time_is_not_listed_changed_size_and_time_are() {
        let base = dir("meta");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/same.txt"), b"same");
        write(&dst.join("root/same.txt"), b"same");
        set_mtime(&src.join("root/same.txt"), secs(1_700_000_000));
        set_mtime(&dst.join("root/same.txt"), secs(1_700_000_000));
        write(&src.join("root/size.txt"), b"12345");
        write(&dst.join("root/size.txt"), b"12");
        write(&src.join("root/time.txt"), b"data");
        write(&dst.join("root/time.txt"), b"data");
        set_mtime(&src.join("root/time.txt"), secs(1_700_000_100));
        set_mtime(&dst.join("root/time.txt"), secs(1_700_000_000));
        let report = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");
        assert!(rows_at(&report, "root/same.txt").is_none());
        assert_eq!(
            rows_at(&report, "root/size.txt").expect("размер").why,
            "размер"
        );
        assert_eq!(
            rows_at(&report, "root/time.txt").expect("время").why,
            "время"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn content_mode_sees_past_equal_metadata_and_ignores_time_only() {
        let base = dir("content");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/diff.txt"), b"aaaa");
        write(&dst.join("root/diff.txt"), b"aaab");
        set_mtime(&src.join("root/diff.txt"), secs(1_700_000_000));
        set_mtime(&dst.join("root/diff.txt"), secs(1_700_000_000));
        write(&src.join("root/clock.txt"), b"same");
        write(&dst.join("root/clock.txt"), b"same");
        set_mtime(&src.join("root/clock.txt"), secs(1_700_000_500));
        set_mtime(&dst.join("root/clock.txt"), secs(1_700_000_000));
        let fast = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("быстрое");
        assert!(rows_at(&fast, "root/diff.txt").is_none(), "мета равная — быстрое молчит");
        assert!(rows_at(&fast, "root/clock.txt").is_some(), "время различается");
        let content = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Content,
            &CancelToken::new(),
        )
        .expect("по содержимому");
        let diff = rows_at(&content, "root/diff.txt").expect("разный байт");
        assert_eq!(diff.status, CompareStatus::Changed);
        assert_eq!(diff.why, "содержимое");
        assert!(rows_at(&content, "root/clock.txt").is_none(), "байты те же — нет строки");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dest_only_is_listed_but_not_selectable_and_type_mismatch_is_named() {
        let base = dir("destonly");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/clash"), b"x");
        std::fs::create_dir_all(dst.join("root/clash")).expect("каталог назначения");
        write(&dst.join("root/extra.txt"), b"y");
        let report = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");
        let clash = rows_at(&report, "root/clash").expect("конфликт типа");
        assert_eq!(clash.status, CompareStatus::TypeMismatch);
        assert!(!clash.selectable());
        let extra = rows_at(&report, "root/extra.txt").expect("лишний в назначении");
        assert_eq!(extra.status, CompareStatus::DestOnly);
        assert!(!extra.selectable());
        assert!(report.pairs(&[PathBuf::from("root/extra.txt")]).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pairs_returns_only_checked_selectable_rows() {
        let base = dir("pairs");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/a.txt"), b"new-a!");
        write(&dst.join("root/a.txt"), b"old");
        write(&src.join("root/b.txt"), b"new-b!");
        write(&dst.join("root/b.txt"), b"old");
        for name in ["a.txt", "b.txt"] {
            set_mtime(&src.join("root").join(name), secs(1_700_000_000));
            set_mtime(&dst.join("root").join(name), secs(1_700_000_000));
        }
        let report = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");

        let one = report.pairs(&[PathBuf::from("root/a.txt")]);
        assert_eq!(one.len(), 1, "выбрана одна строка");
        assert!(one[0].source.ends_with("a.txt"), "{:?}", one[0].source);

        let both = report.pairs(&[
            PathBuf::from("root/a.txt"),
            PathBuf::from("root/b.txt"),
            PathBuf::from("root/a.txt"),
        ]);
        assert_eq!(both.len(), 2, "дубль в выбранном не дублирует пару");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn single_file_source_compares_against_same_name() {
        let base = dir("single");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("one.txt"), b"new!");
        write(&dst.join("one.txt"), b"old");
        // Время одинаковое: иначе на быстрой файловой системе различие во времени
        // записи сделало бы причиной «размер и время», и проверка размера утонула бы.
        set_mtime(&src.join("one.txt"), secs(1_700_000_000));
        set_mtime(&dst.join("one.txt"), secs(1_700_000_000));
        let report = compare_trees(
            &[src.join("one.txt")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");
        let row = rows_at(&report, "one.txt").expect("один файл");
        assert_eq!(row.status, CompareStatus::Changed);
        assert_eq!(row.why, "размер");
        assert_eq!(row.target_modified_ms.is_some(), true);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cancellation_stops_comparison_without_report() {
        let base = dir("cancel");
        let src = base.join("src");
        write(&src.join("root/a.txt"), b"a");
        let token = CancelToken::new();
        token.cancel();
        let result = compare_trees(&[src.join("root")], &base, CompareMode::Fast, &token);
        assert_eq!(result, Err(FsError::Canceled));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn links_compare_by_target() {
        let base = dir("links");
        let src = base.join("src");
        let dst = base.join("dst");
        write(&src.join("root/real.txt"), b"r");
        std::fs::create_dir_all(dst.join("root")).expect("назначение");
        std::os::unix::fs::symlink("real.txt", src.join("root/same-link")).expect("ссылка");
        std::os::unix::fs::symlink("real.txt", dst.join("root/same-link")).expect("ссылка назначения");
        std::os::unix::fs::symlink("other.txt", src.join("root/moved-link")).expect("ссылка");
        std::os::unix::fs::symlink("real.txt", dst.join("root/moved-link")).expect("ссылка назначения");
        std::os::unix::fs::symlink("real.txt", src.join("root/new-link")).expect("новая ссылка");
        let report = compare_trees(
            &[src.join("root")],
            &dst,
            CompareMode::Fast,
            &CancelToken::new(),
        )
        .expect("сравнение");
        assert!(rows_at(&report, "root/same-link").is_none());
        let moved = rows_at(&report, "root/moved-link").expect("цель изменилась");
        assert_eq!(moved.status, CompareStatus::Changed);
        assert_eq!(moved.why, "цель ссылки");
        assert_eq!(
            rows_at(&report, "root/new-link").expect("новая ссылка").status,
            CompareStatus::New
        );
        let pairs = report.pairs(&[PathBuf::from("root/moved-link")]);
        assert_eq!(pairs.len(), 1);
        let copied =
            crate::ops::copy_pairs(&pairs, &CancelToken::new(), crate::ops::VerifyMode::Off)
                .expect("копирование ссылки");
        assert!(copied.error.is_none(), "{:?}", copied.error);
        assert_eq!(
            std::fs::read_link(dst.join("root/moved-link")).expect("ссылка"),
            PathBuf::from("other.txt")
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
