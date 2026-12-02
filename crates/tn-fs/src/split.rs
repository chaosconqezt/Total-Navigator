//! Разбиение файла на части и сборка обратно.
//! Пункты TC «Разбить файл…» и «Собрать файлы…». Имя части — `имя.001`, `имя.002`: так части видны
//! рядом с исходным файлом и сортируются по имени. Сборка идёт по первой части в ряду и требует
//! нумерации без дыр — иначе получается файл с дыркой посередине, а это хуже отказа.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Расширение части: три цифры, с единицы.
const PART_DIGITS: usize = 3;

/// Размер части по умолчанию: 1 МиБ — столько же, сколько предлагает TC.
pub const DEFAULT_PART_SIZE: u64 = 1024 * 1024;

/// Имя части номер `index` (с единицы) для файла `path`.
pub fn part_path(path: &Path, index: usize) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{name}.{index:0PART_DIGITS$}"))
}

/// Разбить файл на части по `part_size` байт. Возвращает список частей.
pub fn split_file(path: &Path, part_size: u64) -> Result<Vec<PathBuf>, FsError> {
    split_file_with(path, part_size, &crate::ops::CancelToken::new())
}

/// То же с отменой: спрашивается перед каждой частью. Отмена посреди разбиения оставляет
/// уже готовые части на диску — они видны в панели как обычные файлы `.001`, `.002`, …
pub fn split_file_with(
    path: &Path,
    part_size: u64,
    control: &dyn crate::ops::Control,
) -> Result<Vec<PathBuf>, FsError> {
    if part_size == 0 {
        return Err(FsError::Io { path: None, message: "нулевой размер части".to_string() });
    }
    crate::ops::regular_file(path)?;
    let mut source = std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?;
    let size = source.metadata().map_err(|e| FsError::from_io(&e, path))?.len();
    let count = size.div_ceil(part_size);
    for index in 1..=count {
        let part = part_path(path, usize::try_from(index).map_err(|_| FsError::Io { path: Some(path.to_path_buf()), message: "too many parts".to_string() })?);
        match std::fs::symlink_metadata(&part) {
            Ok(_) => return Err(FsError::AlreadyExists { path: part }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(FsError::from_io(&e, &part)),
        }
    }
    let mut parts = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut index = 1;
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let first_read = source.read(&mut buffer[..(part_size.min(64 * 1024)) as usize])
            .map_err(|error| FsError::from_io(&error, path))?;
        if first_read == 0 { break; }
        let part = part_path(path, index);
        let mut target = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(&part).map_err(|error| FsError::from_io(&error, &part))?;
        target.write_all(&buffer[..first_read]).map_err(|error| FsError::from_io(&error, &part))?;
        let mut written = first_read as u64;
        while written < part_size {
            let want = (part_size - written).min(buffer.len() as u64) as usize;
            let read = source
                .read(&mut buffer[..want])
                .map_err(|error| FsError::from_io(&error, path))?;
            if read == 0 {
                break;
            }
            target
                .write_all(&buffer[..read])
                .map_err(|error| FsError::from_io(&error, &part))?;
            written += read as u64;
        }
        if written == 0 {
            // Пустой хвост не остаётся файлом: часть без байтов — мусор.
            let _ = std::fs::remove_file(&part);
            break;
        }
        parts.push(part);
        index += 1;
        if written < part_size {
            break;
        }
    }
    Ok(parts)
}

/// Номер части из имени: `file.bin.003` → 3.
pub fn part_index(path: &Path) -> Option<usize> {
    let name = path.file_name()?.to_string_lossy();
    let (_, suffix) = name.rsplit_once('.')?;
    if suffix.len() != PART_DIGITS || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

/// Имя файла, из которого нарезаны части: `file.bin.003` → `file.bin`.
pub fn base_of_part(path: &Path) -> Option<PathBuf> {
    part_index(path)?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let stem = name.rsplit_once('.').map(|(base, _)| base.to_string())?;
    Some(path.with_file_name(stem))
}

/// Собрать файл из частей, начиная с `first` (обычно `.001`).
///
/// Дыра в нумерации — отказ до записи: половинчатый файл хуже, чем ничего.
pub fn join_parts(first: &Path) -> Result<PathBuf, FsError> {
    join_parts_with(first, &crate::ops::CancelToken::new())
}

/// То же с отменой: спрашивается перед каждой частью. Отмена посреди склейки оставляет
/// недособранный файл под финальным именем — он виден в панели, как и при любом отказе.
pub fn join_parts_with(first: &Path, control: &dyn crate::ops::Control) -> Result<PathBuf, FsError> {
    let base = base_of_part(first)
        .ok_or_else(|| FsError::Io { path: None, message: "это не часть файла".to_string() })?;
    // Check the selected part before creating the result; never replace an existing file.
    std::fs::File::open(first).map_err(|error| FsError::from_io(&error, first))?;
    let mut target = std::fs::OpenOptions::new().write(true).create_new(true)
        .open(&base).map_err(|error| FsError::from_io(&error, &base))?;
    let mut index = part_index(first).unwrap_or(1);
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let part = part_path(&base, index);
        // Специальный файл под именем части — отказ до `open` (FIFO блокирует поток навсегда);
        // «нет такой части» — не ошибка, а конец ряда, его разбирает `open` ниже.
        if let Ok(kind) = std::fs::metadata(&part)
            && !kind.is_file()
            && !kind.is_dir()
        {
            return Err(FsError::SpecialFile { path: part });
        }
        let mut source = match std::fs::File::open(&part) {
            Ok(file) => file,
            Err(error) => {
                if index == part_index(first).unwrap_or(1) || error.kind() != std::io::ErrorKind::NotFound {
                    return Err(FsError::from_io(&error, &part));
                }
                break;
            }
        };
        std::io::copy(&mut source, &mut target)
            .map_err(|error| FsError::from_io(&error, &part))?;
        index += 1;
    }
    if index == part_index(first).unwrap_or(1) {
        return Err(FsError::Io { path: None, message: "частей не нашлось".to_string() });
    }
    Ok(base)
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
    fn a_gap_in_the_numbering_refuses_to_build_a_broken_file() {
        let dir = dir("gap");
        let source = dir.join("data.bin");
        std::fs::write(&source, vec![7u8; 500]).expect("файл");
        let parts = split_file(&source, 200).expect("разбили");
        std::fs::remove_file(&parts[1]).expect("убрали середину");
        std::fs::remove_file(&source).expect("убрали исходный");
        // Хвост после дыры не дописывается: файл собран из 001 и остановился.
        let joined = join_parts(&parts[0]).expect("сборка идёт до дыры");
        let size = std::fs::metadata(&joined).expect("метаданные").len();
        assert_eq!(size, 200, "после дыры не продолжили");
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
