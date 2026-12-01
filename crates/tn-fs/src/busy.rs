//! Занят ли файл чужой программой (`FS-SAFETY.md` §6).
//!
//! Правило простое: если файл держит другая программа, операция **не
//! выполняется**, а в отчёт идёт «занято» — слепых повторных попыток нет.
//! Честно сказать «занято» умеет только Windows: там дескриптор с чужим
//! режимом разделения виден как `ERROR_SHARING_VIOLATION`. На Unix такой
//! проверки нет — файл можно удалить, даже если кто-то его читает, поэтому
//! мы не гадаем и возвращаем `None`.

use std::path::Path;

/// Что писать в отчёт, если файл занят.
pub const BUSY_NOTE: &str = "занято: держит другая программа";

/// Причина, по которой файл нельзя трогать прямо сейчас.
///
/// `None` — либо файл свободен, либо система не умеет это сказать (Unix).
pub fn busy_note(path: impl AsRef<Path>) -> Option<String> {
    let path = path.as_ref();
    // Каталог «занят» ровно тогда, когда занят кто-то внутри: проверять его
    // самим открытием на запись бессмысленно, а на Windows — ещё и вредно.
    if std::fs::metadata(path).map(|meta| meta.is_dir()).unwrap_or(false) {
        return None;
    }
    imp::busy_note(path)
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    /// На Unix файл не «занят»: дескрипторы не мешают удалению, а мандатные
    /// блокировки ставят не все программы и не для всех файлов — угадывать
    /// по ним значило бы отказывать в операции на пустом месте.
    pub fn busy_note(_path: &Path) -> Option<String> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use super::BUSY_NOTE;

    /// Коды Windows, которые значат «файл держат», а не «нет прав»:
    /// `ERROR_SHARING_VIOLATION` (32) и `ERROR_LOCK_VIOLATION` (33).
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;

    pub fn busy_note(path: &Path) -> Option<String> {
        // Только для чтения — это не «занято»: открытие на запись отказало бы
        // по правам, и мы назвали бы свободный файл занятым.
        let readonly = std::fs::metadata(path)
            .map(|meta| meta.permissions().readonly())
            .unwrap_or(false);
        if readonly {
            return None;
        }
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(_) => None,
            Err(error) => match error.raw_os_error() {
                Some(code) if code == SHARING_VIOLATION || code == LOCK_VIOLATION => {
                    Some(BUSY_NOTE.to_string())
                }
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-busy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    #[test]
    fn a_plain_file_is_not_busy() {
        let dir = work_dir("plain");
        let path = dir.join("note.txt");
        std::fs::write(&path, "x").expect("файл");
        // Ни одна платформа не должна отказывать в операции над своим файлом.
        assert_eq!(busy_note(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_only_file_is_not_called_busy() {
        // Права — это не занятость: `chmod 444` не повод писать «держит».
        let dir = work_dir("readonly");
        let path = dir.join("locked.txt");
        std::fs::write(&path, "x").expect("файл");
        let mut permissions = std::fs::metadata(&path).expect("метаданные").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).expect("права");
        assert_eq!(busy_note(&path), None);
        let mut permissions = std::fs::metadata(&path).expect("метаданные").permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o644);
        }
        #[cfg(not(unix))]
        {
            // На Windows снятие «только чтение» — обычный способ вернуть права;
            // lint про Unix-«мир-записываемость» здесь не применим.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
        }
        let _ = std::fs::set_permissions(&path, permissions);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_is_never_busy_by_itself() {
        let dir = work_dir("dir");
        let inner = dir.join("sub");
        std::fs::create_dir_all(&inner).expect("подкаталог");
        assert_eq!(busy_note(&inner), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_note_says_what_happened() {
        assert!(BUSY_NOTE.starts_with("занято"));
        assert!(BUSY_NOTE.contains("держит"));
    }
}
