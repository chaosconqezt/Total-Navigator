//! Настройки на диске: единственное место, где программа пишет свои файлы.
//!
//! Путь один и предсказуемый: `$TN_CONFIG_DIR`, иначе `$XDG_CONFIG_HOME/total-navigator`,
//! иначе `$HOME/.config/total-navigator`. Переменная нужна тестам: иначе прогон
//! переписывал бы настоящие настройки человека.
//!
//! Запись — атомарная: временное имя, затем `rename`. Настройки, потерянные из-за
//! оборванного сохранения, — это клавиши, которые «сами сбросились», и объяснять
//! это человеку неприятно.

use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Каталог настроек. Не создаётся: создаст `write`.
pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TN_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("total-navigator");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".config").join("total-navigator")
}

/// Путь файла настроек клавиш.
pub fn keys_path() -> PathBuf {
    dir().join("keys.conf")
}

/// Прочитать файл, если он есть. Отсутствие файла — не ошибка: это умолчания.
pub fn read(path: &Path) -> Result<Option<String>, FsError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(FsError::from_io(&error, path)),
    }
}

/// Записать файл атомарно: временное имя рядом, потом `rename`.
pub fn write(path: &Path, text: &str) -> Result<(), FsError> {
    let parent = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у файла настроек нет каталога".to_string(),
    })?;
    std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
    let spare = parent.join(".keys.conf.part");
    std::fs::write(&spare, text).map_err(|error| FsError::from_io(&error, &spare))?;
    std::fs::rename(&spare, path).map_err(|error| FsError::from_io(&error, path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tn-cfg-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_missing_file_is_the_defaults_not_an_error() {
        let path = scratch("missing").join("keys.conf");
        assert_eq!(read(&path).expect("чтение без ошибки"), None);
    }

    #[test]
    fn what_was_written_is_read_back_and_no_spare_file_is_left() {
        let dir = scratch("roundtrip");
        let path = dir.join("keys.conf");
        write(&path, "copy = ctrl-shift-c\n").expect("запись");
        assert_eq!(
            read(&path).expect("чтение").as_deref(),
            Some("copy = ctrl-shift-c\n")
        );
        assert!(
            !dir.join(".keys.conf.part").exists(),
            "временное имя не должно оставаться рядом"
        );
    }

    #[test]
    fn the_path_can_be_moved_by_the_environment() {
        // Тесты идут параллельно в одном процессе: переменную трогаем только здесь
        // и сразу возвращаем, иначе она протекла бы в другие тесты.
        let before = std::env::var_os("TN_CONFIG_DIR");
        // SAFETY: единственный тест, который трогает эту переменную.
        unsafe {
            std::env::set_var("TN_CONFIG_DIR", "/tmp/tn-cfg-point");
        }
        assert_eq!(keys_path(), PathBuf::from("/tmp/tn-cfg-point/keys.conf"));
        unsafe {
            match before {
                Some(value) => std::env::set_var("TN_CONFIG_DIR", value),
                None => std::env::remove_var("TN_CONFIG_DIR"),
            }
        }
    }
}
