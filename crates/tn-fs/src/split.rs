//! Разбиение файла на части и сборка обратно.
//! Пункты TC «Разбить файл…» и «Собрать файлы…». Имя части — `имя.001`, `имя.002`: так части видны
//! рядом с исходным файлом и сортируются по имени. Сборка идёт по первой части в ряду и требует
//! нумерации без дыр — иначе получается файл с дыркой посередине, а это хуже отказа.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::ops::{Control, OpReport};

/// Расширение части: три цифры, с единицы.
const PART_DIGITS: usize = 3;

/// Размер части по умолчанию: 1 МиБ — столько же, сколько предлагает TC.
pub const DEFAULT_PART_SIZE: u64 = 1024 * 1024;
/// Предел числа создаваемых имён: ошибочный размер в байт не создаёт миллионы файлов.
pub const MAX_SPLIT_PARTS: u64 = 10_000;

/// Имя части номер `index` (с единицы) для файла `path`.
///
/// Имя собирается из `OsStr`, а не из строки: имя с байтами не в UTF-8 (`data-\xFF.bin`) в
/// `String` не помещается, и `to_string_lossy` подменил бы их на `<FFFD>` — часть получила бы
/// другое имя, а сборка искала бы не те байты. Строкой имя становится только там, где его
/// показывают.
pub fn part_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{index:0PART_DIGITS$}"));
    path.with_file_name(name)
}

/// Разбить файл на части по `part_size` байт. Возвращает список частей — для звонящих, которым итог
/// не нужен; кому нужен (панель, протокол) — `split_file_with`, он отвечает `OpReport`.
pub fn split_file(path: &Path, part_size: u64) -> Result<Vec<PathBuf>, FsError> {
    let report = split_file_with(path, part_size, &crate::ops::CancelToken::new());
    match report.error {
        Some(error) => Err(error),
        None if report.canceled => Err(FsError::Canceled),
        None => Ok(report.created),
    }
}

/// То же с отменой и с итогом: спрашивается перед каждой частью.
///
/// Отмена посреди разбиения оставляет уже готовые части на диске — они называются в `created`, а
/// недописанная часть — в `parts_left` (`FS-SAFETY.md` §1.5). Раньше ответ был списком путей, и
/// сказать «половина сделана» было нечем.
pub fn split_file_with(path: &Path, part_size: u64, control: &dyn Control) -> OpReport {
    let mut report = OpReport::default();
    match split_into(path, part_size, control, &mut report) {
        Ok(()) => {}
        Err(FsError::Canceled) => report.canceled = true,
        Err(error) => report.error = Some(error),
    }
    report
}

/// Разбиение выбранного снимка: очередь не должна читать замену под прежним именем.
pub fn split_file_confirmed_with(
    shot: &crate::ops::Snapshot,
    part_size: u64,
    control: &dyn Control,
) -> OpReport {
    let mut report = OpReport::default();
    match split_into_checked(
        &shot.path,
        part_size,
        control,
        &mut report,
        Some(shot),
        |_| {},
    ) {
        Ok(()) => {}
        Err(FsError::Canceled) => report.canceled = true,
        Err(error) => report.error = Some(error),
    }
    report
}

/// Сама работа: каждая готовая часть называется в `report.created`, недописанная — в `parts_left`.
fn split_into(
    path: &Path,
    part_size: u64,
    control: &dyn Control,
    report: &mut OpReport,
) -> Result<(), FsError> {
    split_into_with(path, part_size, control, report, |_| {})
}

/// Шов для детерминированной подмены завершённой части в тестах.
fn split_into_with(
    path: &Path,
    part_size: u64,
    control: &dyn Control,
    report: &mut OpReport,
    mut after_part_write: impl FnMut(&Path),
) -> Result<(), FsError> {
    split_into_checked(
        path,
        part_size,
        control,
        report,
        None,
        &mut after_part_write,
    )
}

fn split_into_checked(
    path: &Path,
    part_size: u64,
    control: &dyn Control,
    report: &mut OpReport,
    expected: Option<&crate::ops::Snapshot>,
    mut after_part_write: impl FnMut(&Path),
) -> Result<(), FsError> {
    if part_size == 0 {
        return Err(FsError::Io {
            path: None,
            message: "нулевой размер части".to_string(),
        });
    }
    if expected.is_some_and(|shot| {
        shot.path.as_path() != path || shot.is_symlink || shot.is_dir || !shot.still_same()
    }) {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    // На Linux подтверждённый объект закрепляется при открытии, а не только по имени.
    #[cfg(target_os = "linux")]
    let mut source = if let Some(shot) = expected {
        crate::ops::open_regular_snapshot_read(shot)?
    } else {
        crate::ops::open_regular_for_copy(path)?
    };
    #[cfg(not(target_os = "linux"))]
    let mut source = crate::ops::open_regular_for_copy(path)?;
    let metadata = source
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    let initial = crate::ops::snapshot_from_metadata(path, &metadata);
    if expected.is_some_and(|shot| !shot.same_element(&initial) || !shot.still_same()) {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let size = metadata.len();
    let count = size.div_ceil(part_size);
    if count > MAX_SPLIT_PARTS {
        return Err(FsError::Unsupported {
            what: "разбиение создаст больше 10000 частей",
        });
    }
    for index in 1..=count {
        let part = part_path(
            path,
            usize::try_from(index).map_err(|_| FsError::Io {
                path: Some(path.to_path_buf()),
                message: "too many parts".to_string(),
            })?,
        );
        match std::fs::symlink_metadata(&part) {
            Ok(_) => return Err(FsError::AlreadyExists { path: part }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(FsError::from_io(&e, &part)),
        }
    }
    let mut buffer = vec![0u8; 64 * 1024];
    let mut index = 1;
    let mut remaining = size;
    let mut created_shots = Vec::new();
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        if remaining == 0 {
            break;
        }
        // Не создаём неограниченно новые части у растущего источника: читаем только
        // размер, увиденный при открытии, затем проверяем снимок.
        let part_bytes = part_size.min(remaining);
        let first_read = source
            .read(&mut buffer[..part_bytes.min(64 * 1024) as usize])
            .map_err(|error| FsError::from_io(&error, path))?;
        if first_read == 0 {
            return Err(FsError::ElementChanged {
                path: path.to_path_buf(),
            });
        }
        let part = part_path(path, index);
        let mut target = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .map_err(|error| FsError::from_io(&error, &part))?;
        // Пока часть не дописана, она — остаток на диске; если запись сорвётся, отчёт назовёт её,
        // а не промолчит.
        report.parts_left.push(part.clone());
        control.start_file(&part, part_bytes);
        target
            .write_all(&buffer[..first_read])
            .map_err(|error| FsError::from_io(&error, &part))?;
        control.add_bytes(first_read as u64);
        let mut written = first_read as u64;
        while written < part_bytes {
            if control.is_cancelled() {
                return Err(FsError::Canceled);
            }
            let want = (part_bytes - written).min(buffer.len() as u64) as usize;
            let read = source
                .read(&mut buffer[..want])
                .map_err(|error| FsError::from_io(&error, path))?;
            if read == 0 {
                return Err(FsError::ElementChanged {
                    path: path.to_path_buf(),
                });
            }
            target
                .write_all(&buffer[..read])
                .map_err(|error| FsError::from_io(&error, &part))?;
            control.add_bytes(read as u64);
            written += read as u64;
        }
        // Имя могли заменить, пока запись шла через открытый дескриптор. Не объявляем
        // подменённое имя готовой частью; оставляем его кандидатом на проверку.
        target
            .sync_all()
            .map_err(|error| FsError::from_io(&error, &part))?;
        after_part_write(&part);
        let written_metadata = target
            .metadata()
            .map_err(|error| FsError::from_io(&error, &part))?;
        let written_shot = crate::ops::snapshot_from_metadata(&part, &written_metadata);
        if !written_shot.still_same() {
            return Err(FsError::ElementChanged { path: part });
        }
        // Часть дописана: из остатка — в сделанное.
        report.parts_left.pop();
        report.files += 1;
        report.bytes += written;
        report.created.push(part);
        created_shots.push(written_shot);
        remaining -= written;
        index += 1;
    }
    // До окончательного успеха проверяем и уже завершённые части ряда.
    for shot in &created_shots {
        if !shot.still_same() {
            report.possibly_changed.push(shot.path.clone());
            return Err(FsError::ElementChanged {
                path: shot.path.clone(),
            });
        }
    }
    // Не называем ряд полной копией, если источник изменился при чтении или имя сменилось.
    let after_open = source
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    let after_path = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if !initial.same_element(&crate::ops::snapshot_from_metadata(path, &after_open))
        || !initial.same_element(&crate::ops::snapshot_from_metadata(path, &after_path))
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// Номер части из имени: `file.bin.003` → 3.
///
/// Оба разбора (`extension`/`file_stem`) работают с `OsStr`, поэтому имя файла может быть
/// каким угодно: от части требуется только ASCII-хвост из трёх цифр. Точка в начале имени
/// частью не делает (`.001` — скрытый файл), это поведение `Path::extension`.
pub fn part_index(path: &Path) -> Option<usize> {
    let suffix = path.extension()?.to_str()?;
    // Не «ровно три цифры», а **не меньше**: `part_path` печатает `.1000` для тысячной части
    // (ширина — минимум), и разбор, знавший только `NNN`, не видел хвост за `.999`. Пробы и
    // проверка дыр пользуются этим же разбором — одним на всё дерево.
    if suffix.len() < PART_DIGITS || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

/// Имя файла, из которого нарезаны части: `file.bin.003` → `file.bin`.
pub fn base_of_part(path: &Path) -> Option<PathBuf> {
    part_index(path)?;
    let stem = path.file_stem()?;
    Some(path.with_file_name(stem))
}

/// Собрать файл из частей, начиная с `first` (обычно `.001`) — прежняя сигнатура для звонящих,
/// которым итог не нужен.
///
/// Дыра в нумерации — отказ до записи: половинчатый файл хуже, чем ничего.
pub fn join_parts(first: &Path) -> Result<PathBuf, FsError> {
    let report = join_parts_with(first, &crate::ops::CancelToken::new());
    match report.error {
        Some(error) => Err(error),
        None if report.canceled => Err(FsError::Canceled),
        None => match report.created.first() {
            Some(base) => Ok(base.clone()),
            None => Err(FsError::Canceled),
        },
    }
}

/// То же с отменой и с итогом: склеенный файл называется в `created`, недособранный —
/// в `parts_left`. Отмена посреди склейки оставляет файл под финальным именем, и он виден в панели:
/// промолчать об этом значило бы оставить человека с половиной файла, о которой он не знает.
pub fn join_parts_with(first: &Path, control: &dyn Control) -> OpReport {
    let mut report = OpReport::default();
    match join_into(first, control, &mut report) {
        Ok(()) => {}
        Err(FsError::Canceled) => report.canceled = true,
        Err(error) => report.error = Some(error),
    }
    report
}

/// Проверить выбранную часть и сохранить её снимок между выбором и запуском очереди.
pub fn join_parts_confirmed_with(shot: &crate::ops::Snapshot, control: &dyn Control) -> OpReport {
    let mut report = OpReport::default();
    match join_into_checked(&shot.path, control, &mut report, Some(shot), |_| {}, |_| {}) {
        Ok(()) => {}
        Err(FsError::Canceled) => report.canceled = true,
        Err(error) => report.error = Some(error),
    }
    report
}

/// Сама работа: собранный файл — в `created`, недособранный — в `parts_left`.
fn join_into(first: &Path, control: &dyn Control, report: &mut OpReport) -> Result<(), FsError> {
    join_into_with(first, control, report, |_| {}, |_| {})
}

/// Шов для проверки подмены между снимком очередной части и открытием.
fn join_into_with(
    first: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    mut before_open: impl FnMut(&Path),
    after_join_write: impl FnOnce(&Path),
) -> Result<(), FsError> {
    join_into_checked(
        first,
        control,
        report,
        None,
        &mut before_open,
        after_join_write,
    )
}

fn join_into_checked(
    first: &Path,
    control: &dyn Control,
    report: &mut OpReport,
    expected: Option<&crate::ops::Snapshot>,
    mut before_open: impl FnMut(&Path),
    after_join_write: impl FnOnce(&Path),
) -> Result<(), FsError> {
    let base = base_of_part(first).ok_or_else(|| FsError::Io {
        path: None,
        message: "это не часть файла".to_string(),
    })?;
    let start = part_index(first).unwrap_or(1);
    if start != 1 {
        return Err(FsError::Io {
            path: Some(first.to_path_buf()),
            message: "сборка должна начинаться с первой части (.001)".to_string(),
        });
    }
    // Проверка записи **до** открытия: канал без писателя заблокировал бы поток навсегда, а
    // устройство читалось бы мимо всякой отмены. Смотрим саму запись (`symlink_metadata`), не цель
    // Ссылки: внутрь ссылки не идём (`FS-SAFETY.md` §7).
    let selected = check_part(first)?;
    if expected.is_some_and(|shot| {
        shot.path.as_path() != first || !shot.same_element(&selected) || !shot.still_same()
    }) {
        return Err(FsError::ElementChanged {
            path: first.to_path_buf(),
        });
    }
    // Ряд проверяется **до** создания результата: дыра в нумерации — отказ, а не файл с
    // дыркой посередине. Проверка идёт по каталогу, а не по ходу склейки: иначе отказ
    // случался бы, когда половина уже записана под финальным именем.
    let last = last_part(&base, start)?;
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&base)
        .map_err(|error| FsError::from_io(&error, &base))?;
    // Под финальным именем пока недособранное: если работа встанет, отчёт обязан это назвать.
    report.parts_left.push(base.clone());
    let mut index = start;
    let mut written = 0u64;
    let mut read_parts = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let part = part_path(&base, index);
        // Даже последняя из ранее увиденных частей обязательна: её исчезновение — не конец ряда.
        let shot = match check_part(&part) {
            Ok(shot) => shot,
            Err(FsError::NotFound { .. }) => {
                return Err(FsError::MissingPart { path: part, index });
            }
            Err(error) => return Err(error),
        };
        if index == start && expected.is_some_and(|expected| !expected.same_element(&shot)) {
            return Err(FsError::ElementChanged { path: part });
        }
        control.start_file(&part, shot.size);
        before_open(&part);
        #[cfg(target_os = "linux")]
        let mut source = match crate::ops::open_regular_snapshot_read(&shot) {
            Ok(file) => file,
            Err(FsError::NotFound { .. }) => {
                return Err(FsError::MissingPart { path: part, index });
            }
            Err(error) => return Err(error),
        };
        #[cfg(not(target_os = "linux"))]
        let mut source = {
            // На остальных ОС окно открытия остаётся: см. ограничение в FS-SAFETY.
            let file =
                std::fs::File::open(&part).map_err(|error| FsError::from_io(&error, &part))?;
            let meta = file
                .metadata()
                .map_err(|error| FsError::from_io(&error, &part))?;
            if !meta.file_type().is_file()
                || !shot.same_element(&crate::ops::snapshot_from_metadata(&part, &meta))
            {
                return Err(FsError::ElementChanged { path: part });
            }
            file
        };
        // Части могут быть очень большими. Проверяем отмену между блоками, а не только
        // между файлами; недособранное имя уже отмечено в parts_left.
        let mut remaining = shot.size;
        while remaining > 0 {
            if control.is_cancelled() {
                return Err(FsError::Canceled);
            }
            let want = remaining.min(buffer.len() as u64) as usize;
            let read = match source.read(&mut buffer[..want]) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(FsError::from_io(&error, &part)),
            };
            if read == 0 {
                return Err(FsError::ElementChanged { path: part });
            }
            target
                .write_all(&buffer[..read])
                .map_err(|error| FsError::from_io(&error, &base))?;
            control.add_bytes(read as u64);
            written += read as u64;
            remaining -= read as u64;
        }
        let after = source
            .metadata()
            .map_err(|error| FsError::from_io(&error, &part))?;
        if !shot.same_element(&crate::ops::snapshot_from_metadata(&part, &after))
            || !shot.still_same()
        {
            return Err(FsError::ElementChanged { path: part });
        }
        control.add_file();
        read_parts.push(shot);
        if index == last {
            break;
        }
        index += 1;
    }
    for shot in &read_parts {
        if !shot.still_same() {
            return Err(FsError::ElementChanged {
                path: shot.path.clone(),
            });
        }
    }
    if has_part_after(&base, last)? {
        return Err(FsError::Io {
            path: Some(base.clone()),
            message: "ряд частей изменился при сборке".to_string(),
        });
    }
    target
        .sync_all()
        .map_err(|error| FsError::from_io(&error, &base))?;
    after_join_write(&base);
    let output_metadata = target
        .metadata()
        .map_err(|error| FsError::from_io(&error, &base))?;
    if !crate::ops::snapshot_from_metadata(&base, &output_metadata).still_same() {
        return Err(FsError::ElementChanged { path: base });
    }
    // Файл собран целиком: он больше не остаток.
    report.parts_left.pop();
    report.files += 1;
    report.bytes += written;
    report.created.push(base.clone());
    // Полнота ряда: пропуск в середине виден по каталогу, а **последней** части — нет: коду неоткуда
    // узнать, что ряд должен был быть длиннее. Обещать «собрано всё» нечем, поэтому отчёт говорит,
    // сколько частей вошло, и что полнота не подтверждена.
    report.notes.push(format!(
        "частей: {}; полнота ряда не подтверждена — длина файла неизвестна",
        read_parts.len()
    ));
    Ok(())
}

/// Запись под именем части — обычный файл? Ссылка тоже отказ: читать её цель без явного подтверждения
/// не будем (`FS-SAFETY.md` §7).
fn check_part(path: &Path) -> Result<crate::ops::Snapshot, FsError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if metadata.file_type().is_symlink() {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "часть — символическая ссылка: читать её цель не будем".to_string(),
        });
    }
    if !metadata.is_file() {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    Ok(crate::ops::snapshot_from_metadata(path, &metadata))
}

/// Есть ли в ряду часть с номером больше `index`: этим отличается «конец ряда» от «дыра».
fn has_part_after(base: &Path, index: usize) -> Result<bool, FsError> {
    let dir = base.parent().unwrap_or(Path::new(".")).to_path_buf();
    let read = std::fs::read_dir(&dir).map_err(|error| FsError::from_io(&error, &dir))?;
    for item in read {
        let item = item.map_err(|error| FsError::from_io(&error, &dir))?;
        let path = item.path();
        if base_of_part(&path).as_deref() != Some(base) {
            continue;
        }
        if part_index(&path).is_some_and(|found| found > index) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Последний увиденный номер; пропуск в ряду — отказ до создания результата.
fn last_part(base: &Path, start: usize) -> Result<usize, FsError> {
    let dir = base.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut present = std::collections::BTreeSet::new();
    let read = std::fs::read_dir(&dir).map_err(|error| FsError::from_io(&error, &dir))?;
    for item in read {
        let item = item.map_err(|error| FsError::from_io(&error, &dir))?;
        let path = item.path();
        // Чужой ряд и файл с похожим именем не в счёт: сравнивается имя без номера.
        if base_of_part(&path).as_deref() != Some(base) {
            continue;
        }
        if let Some(index) = part_index(&path)
            && index >= start
        {
            present.insert(index);
        }
    }
    let mut expected = start;
    for &index in &present {
        if index != expected {
            return Err(FsError::MissingPart {
                path: part_path(base, expected),
                index: expected,
            });
        }
        if let Some(next) = expected.checked_add(1) {
            expected = next;
        }
    }
    Ok(present.last().copied().unwrap_or(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-split-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    #[test]
    fn join_refuses_to_publish_a_tail_part_under_the_full_base_name() {
        let dir = dir("tail-start");
        let base = dir.join("archive.bin");
        let first = part_path(&base, 1);
        let second = part_path(&base, 2);
        std::fs::write(&first, b"first").expect("первая часть");
        std::fs::write(&second, b"tail").expect("вторая часть");

        let report = join_parts_with(&second, &crate::ops::CancelToken::new());
        assert!(
            matches!(&report.error, Some(FsError::Io { message, .. }) if message.contains("первой части")),
            "сборка с .002 явно отвергнута: {report:?}"
        );
        assert!(
            !base.exists(),
            "усечённый результат под полным именем не создан"
        );
        assert!(report.created.is_empty() && report.parts_left.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn confirmed_sources_are_not_replaced_while_waiting() {
        let dir = dir("queued-replaced");
        let source = dir.join("source");
        let first = dir.join("output.001");
        std::fs::write(&source, b"chosen").unwrap();
        std::fs::write(&first, b"part").unwrap();
        let source_shot = crate::ops::snapshot(&source).unwrap();
        let part_shot = crate::ops::snapshot(&first).unwrap();
        std::fs::rename(&source, dir.join("saved-source")).unwrap();
        std::fs::write(&source, b"other file").unwrap();
        std::fs::rename(&first, dir.join("saved-part")).unwrap();
        std::fs::write(&first, b"other part").unwrap();
        let cancel = crate::ops::CancelToken::new();
        let split = split_file_confirmed_with(&source_shot, 2, &cancel);
        assert!(
            matches!(&split.error, Some(FsError::ElementChanged { .. })),
            "{split:?}"
        );
        assert!(!part_path(&source, 1).exists());
        let join = join_parts_confirmed_with(&part_shot, &cancel);
        assert!(
            matches!(&join.error, Some(FsError::ElementChanged { .. })),
            "{join:?}"
        );
        assert!(!dir.join("output").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn split_refuses_excessive_part_count_before_creating_anything() {
        let dir = dir("too-many-parts");
        let source = dir.join("source");
        std::fs::write(&source, vec![0; MAX_SPLIT_PARTS as usize + 1]).unwrap();
        let report = split_file_with(&source, 1, &crate::ops::CancelToken::new());
        assert!(
            matches!(&report.error, Some(FsError::Unsupported { .. })),
            "{report:?}"
        );
        assert!(!part_path(&source, 1).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_last_part_that_disappears_after_the_scan_is_not_a_successful_join() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct RemoveLast {
            last: PathBuf,
            done: AtomicBool,
        }
        impl Control for RemoveLast {
            fn is_cancelled(&self) -> bool {
                if !self.done.swap(true, Ordering::SeqCst) {
                    std::fs::remove_file(&self.last).expect("последняя часть исчезла");
                }
                false
            }
        }
        let dir = dir("last-disappears");
        let base = dir.join("data.bin");
        let first = part_path(&base, 1);
        let last = part_path(&base, 2);
        std::fs::write(&first, b"first").expect("первая часть");
        std::fs::write(&last, b"last").expect("последняя часть");
        let report = join_parts_with(
            &first,
            &RemoveLast {
                last: last.clone(),
                done: AtomicBool::new(false),
            },
        );
        assert!(
            matches!(&report.error, Some(FsError::MissingPart { path, index: 2 }) if path == &last),
            "{report:?}"
        );
        assert_eq!(
            report.parts_left,
            vec![base.clone()],
            "недособранный файл назван"
        );
        assert!(report.created.is_empty(), "результат не объявлен собранным");
        assert_eq!(std::fs::read(&base).expect("частичный результат"), b"first");
        assert_eq!(std::fs::read(&first).expect("исходная часть"), b"first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_growing_part_does_not_extend_the_join_without_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Grow {
            path: PathBuf,
            calls: AtomicUsize,
        }
        impl Control for Grow {
            fn is_cancelled(&self) -> bool {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    use std::io::Write as _;
                    std::fs::OpenOptions::new()
                        .append(true)
                        .open(&self.path)
                        .unwrap()
                        .write_all(b"extra data")
                        .unwrap();
                }
                false
            }
        }
        let dir = dir("growing-part");
        let first = dir.join("file.001");
        let output = dir.join("file");
        std::fs::write(&first, b"abcd").unwrap();
        let report = join_parts_with(
            &first,
            &Grow {
                path: first.clone(),
                calls: AtomicUsize::new(0),
            },
        );
        assert!(
            matches!(&report.error, Some(FsError::ElementChanged { .. })),
            "{report:?}"
        );
        assert_eq!(report.parts_left, vec![output.clone()]);
        assert_eq!(std::fs::read(output).unwrap(), b"abcd");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_part_changed_after_reading_stops_the_join() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct ChangeFirst {
            first: PathBuf,
            checks: AtomicUsize,
        }
        impl Control for ChangeFirst {
            fn is_cancelled(&self) -> bool {
                if self.checks.fetch_add(1, Ordering::SeqCst) == 1 {
                    std::fs::write(&self.first, b"different").expect("часть изменилась");
                }
                false
            }
        }
        let dir = dir("changed-after-read");
        let base = dir.join("data.bin");
        let first = part_path(&base, 1);
        std::fs::write(&first, b"first").expect("первая часть");
        std::fs::write(part_path(&base, 2), b"last").expect("вторая часть");
        let report = join_parts_with(
            &first,
            &ChangeFirst {
                first: first.clone(),
                checks: AtomicUsize::new(0),
            },
        );
        assert!(
            matches!(&report.error, Some(FsError::ElementChanged { path }) if path == &first),
            "{report:?}"
        );
        assert!(
            report.created.is_empty(),
            "изменившийся ряд не считается собранным"
        );
        assert_eq!(report.parts_left, vec![base]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn join_refuses_a_part_swapped_for_a_symlink_before_opening() {
        let root = dir("join-symlink-race");
        let first = root.join("whole.001");
        let saved = root.join("saved-original");
        let foreign = root.join("foreign");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        let mut report = OpReport::default();
        let error = join_into_with(
            &first,
            &crate::ops::CancelToken::new(),
            &mut report,
            |part| {
                std::fs::rename(part, &saved).unwrap();
                std::os::unix::fs::symlink(&foreign, part).unwrap();
            },
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert!(report.created.is_empty());
        assert_eq!(report.parts_left, vec![root.join("whole")]);
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"first");
        assert!(
            std::fs::symlink_metadata(&first)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn join_reports_a_substituted_output_without_claiming_success() {
        let root = dir("join-output-race");
        let first = root.join("whole.001");
        let base = root.join("whole");
        let saved = root.join("saved-output");
        std::fs::write(&first, b"part data").unwrap();
        let mut report = OpReport::default();
        let error = join_into_with(
            &first,
            &crate::ops::CancelToken::new(),
            &mut report,
            |_| {},
            |path| {
                std::fs::rename(path, &saved).unwrap();
                std::fs::write(path, b"foreign").unwrap();
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert!(report.created.is_empty());
        assert_eq!(report.parts_left, vec![base.clone()]);
        assert_eq!(std::fs::read(base).unwrap(), b"foreign");
        assert_eq!(std::fs::read(saved).unwrap(), b"part data");
        assert_eq!(std::fs::read(first).unwrap(), b"part data");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn split_reports_substituted_output_instead_of_claiming_it_as_created() {
        let root = dir("split-part-race");
        let source = root.join("source");
        let saved = root.join("saved-part");
        std::fs::write(&source, b"abcdef").unwrap();
        let mut report = OpReport::default();
        let error = split_into_with(
            &source,
            4,
            &crate::ops::CancelToken::new(),
            &mut report,
            |part| {
                std::fs::rename(part, &saved).unwrap();
                std::fs::write(part, b"foreign").unwrap();
            },
        )
        .unwrap_err();
        let part = part_path(&source, 1);
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert!(report.created.is_empty());
        assert_eq!(report.parts_left, vec![part.clone()]);
        assert_eq!(std::fs::read(&part).unwrap(), b"foreign");
        assert_eq!(std::fs::read(saved).unwrap(), b"abcd");
        assert_eq!(std::fs::read(source).unwrap(), b"abcdef");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_during_a_large_part_keeps_the_incomplete_file_named() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct StopAfterFirstChunk(AtomicUsize);
        impl Control for StopAfterFirstChunk {
            fn is_cancelled(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst) >= 2
            }
        }
        let root = dir("cancel-large-join");
        let first = root.join("whole.001");
        let base = root.join("whole");
        std::fs::write(&first, vec![42u8; 200_000]).unwrap();
        let report = join_parts_with(&first, &StopAfterFirstChunk(AtomicUsize::new(0)));
        assert!(report.canceled);
        assert!(report.created.is_empty());
        assert_eq!(report.parts_left, vec![base.clone()]);
        assert_eq!(std::fs::metadata(base).unwrap().len(), 64 * 1024);
        assert_eq!(std::fs::metadata(first).unwrap().len(), 200_000);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_during_splitting_keeps_the_incomplete_part_named() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct StopAfterFirstChunk(AtomicUsize);
        impl Control for StopAfterFirstChunk {
            fn is_cancelled(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst) >= 1
            }
        }
        let root = dir("cancel-large-split");
        let source = root.join("source");
        std::fs::write(&source, vec![42u8; 200_000]).unwrap();
        let report = split_file_with(&source, 200_000, &StopAfterFirstChunk(AtomicUsize::new(0)));
        let part = part_path(&source, 1);
        assert!(report.canceled);
        assert!(report.created.is_empty());
        assert_eq!(report.parts_left, vec![part.clone()]);
        assert_eq!(std::fs::metadata(part).unwrap().len(), 64 * 1024);
        assert_eq!(std::fs::metadata(source).unwrap().len(), 200_000);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn split_reports_source_modified_during_the_operation() {
        let root = dir("split-source-race");
        let source = root.join("source");
        std::fs::write(&source, b"abcdef").unwrap();
        let mut report = OpReport::default();
        let mut first = true;
        let error = split_into_with(
            &source,
            3,
            &crate::ops::CancelToken::new(),
            &mut report,
            |_| {
                if first {
                    first = false;
                    std::fs::write(&source, b"new contents").unwrap();
                }
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert!(
            !report.created.is_empty(),
            "уже созданные части остаются названы"
        );
        assert_eq!(std::fs::read(source).unwrap(), b"new contents");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_growing_source_does_not_create_parts_beyond_the_initial_size() {
        let root = dir("split-growing");
        let source = root.join("source");
        std::fs::write(&source, b"abcdef").unwrap();
        let mut report = OpReport::default();
        let mut grew = false;
        let error = split_into_with(
            &source,
            3,
            &crate::ops::CancelToken::new(),
            &mut report,
            |_| {
                if !grew {
                    grew = true;
                    std::fs::write(&source, b"abcdefghijklmnop").unwrap();
                }
            },
        )
        .unwrap_err();
        assert!(matches!(error, FsError::ElementChanged { .. }));
        assert_eq!(report.created.len(), 2);
        assert!(!part_path(&source, 3).exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_is_split_into_numbered_parts_and_joined_back_exactly() {
        let dir = dir("roundtrip");
        let source = dir.join("data.bin");
        let bytes: Vec<u8> = (0..1000u32).map(|value| (value % 251) as u8).collect();
        std::fs::write(&source, &bytes).expect("файл");

        let parts = split_file(&source, 300).expect("разбили");
        assert_eq!(parts.len(), 4, "1000 байт по 300 — четыре части");
        assert_eq!(parts[0].file_name().unwrap(), "data.bin.001");
        assert_eq!(parts[3].file_name().unwrap(), "data.bin.004");
        assert_eq!(part_index(&parts[2]), Some(3));
        assert_eq!(base_of_part(&parts[0]).unwrap(), source);

        std::fs::remove_file(&source).expect("убрали исходный");
        let joined = join_parts(&parts[0]).expect("собрали");
        assert_eq!(joined, source);
        assert_eq!(std::fs::read(&joined).expect("читаем"), bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gap_in_the_numbering_refuses_and_names_the_missing_part() {
        let dir = dir("gap");
        let source = dir.join("data.bin");
        std::fs::write(&source, vec![7u8; 500]).expect("файл");
        let parts = split_file(&source, 200).expect("разбили");
        std::fs::remove_file(&parts[1]).expect("убрали середину");
        std::fs::remove_file(&source).expect("убрали исходный");
        // Раньше здесь собирались первые 200 байт и тест это сторожил: файл с дыркой
        // посередине выглядел собранным. Теперь — отказ до записи, с номером дыры.
        let error = join_parts(&parts[0]).expect_err("дыра — отказ, а не половина");
        match error {
            FsError::MissingPart { path, index } => {
                assert_eq!(index, 2, "номер дыры — 2");
                assert_eq!(path, parts[1], "названа та часть, которой нет");
            }
            other => panic!("ожидали missing-part, получили {other:?}"),
        }
        assert!(
            !source.exists(),
            "результат не создан вовсе: половина под финальным именем — это не файл"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_short_tail_is_not_a_gap() {
        // Сосед без номера части и часть чужого ряда дырой не считаются.
        let dir = dir("tail");
        let source = dir.join("data.bin");
        std::fs::write(&source, vec![3u8; 300]).expect("файл");
        let parts = split_file(&source, 200).expect("разбили");
        std::fs::write(dir.join("data.bin.notes"), "не часть".as_bytes()).expect("сосед");
        std::fs::write(dir.join("other.bin.009"), "чужой ряд".as_bytes()).expect("чужой ряд");
        std::fs::remove_file(&source).expect("убрали исходный");
        let joined = join_parts(&parts[0]).expect("ряд цел");
        assert_eq!(std::fs::read(&joined).expect("читаем").len(), 300);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_name_with_bytes_outside_utf8_survives_split_and_join() {
        use std::os::unix::ffi::OsStringExt;

        let dir = dir("nonutf8");
        let mut name = b"data-".to_vec();
        name.extend_from_slice(&[0xFF, 0xFE]);
        name.extend_from_slice(b".bin");
        let source = dir.join(std::ffi::OsString::from_vec(name.clone()));
        let bytes: Vec<u8> = (0..700u32).map(|value| (value % 241) as u8).collect();
        std::fs::write(&source, &bytes).expect("файл");

        let parts = split_file(&source, 300).expect("разбили");
        let part_name = b"data-\xFF\xFE.bin.001".to_vec();
        assert_eq!(
            parts[0].file_name().expect("имя").as_encoded_bytes(),
            part_name.as_slice(),
            "байты имени части не подменены на U+FFFD"
        );
        assert_eq!(base_of_part(&parts[0]).expect("имя файла"), source);
        assert_eq!(part_index(&parts[1]), Some(2));

        std::fs::remove_file(&source).expect("убрали исходный");
        let joined = join_parts(&parts[0]).expect("собрали");
        assert_eq!(std::fs::read(&joined).expect("читаем"), bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_part_size_is_refused() {
        let dir = dir("zero");
        let source = dir.join("data.bin");
        std::fs::write(&source, b"x").expect("файл");
        assert!(split_file(&source, 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
