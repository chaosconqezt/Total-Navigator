//! Настройки на диске: единственное место, где программа пишет свои файлы.
//! Путь один: `$TN_CONFIG_DIR`, иначе `$XDG_CONFIG_HOME/total-navigator`, иначе
//! `$HOME/.config/total-navigator` (переменная нужна тестам — иначе прогон переписывал бы настоящие
//! настройки). Запись атомарная (временное имя → `rename`): потерянные настройки = «клавиши сбросились».

use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Каталог настроек. Не создаётся: создаст `write`.
pub fn dir() -> PathBuf {
    dir_from(|name| std::env::var_os(name))
}

/// Каталог настроек по значениям переменных окружения.
/// Без `#[cfg]` и без чтения окружения — чтобы правила проверялись тестом на любой системе. Windows
/// не знает `HOME` и `XDG_CONFIG_HOME`: раньше `dir()` брал `HOME`, не находил и возвращал
/// `.config/total-navigator` — **путь относительно текущего каталога**, и настройки уезжали туда.
fn dir_from(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    if let Some(dir) = env("TN_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        // `%APPDATA%` — то же место, куда пишут настройки программы Windows.
        if let Some(dir) = env("APPDATA") {
            return PathBuf::from(dir).join("total-navigator");
        }
        if let Some(profile) = env("USERPROFILE") {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Roaming")
                .join("total-navigator");
        }
    }
    if let Some(dir) = env("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("total-navigator");
    }
    // Последняя опора — домашний каталог. Ни его, ни прочих переменных нет —
    // остаётся системный временный каталог: писать в текущий каталог нельзя,
    // оттуда настройки не найдутся при следующем запуске.
    match env("HOME").or_else(|| env("USERPROFILE")) {
        Some(home) => PathBuf::from(home).join(".config").join("total-navigator"),
        None => std::env::temp_dir().join("total-navigator"),
    }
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
    // Временное имя — по имени файла и с номером процесса: два экземпляра программы пишут настройки
    // одновременно, и общее имя `.keys.conf.part` означало бы, что один читает чужую половину строки.
    // Имя файла в нём потому, что `write` пишет не только `keys.conf`.
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".to_string());
    let spare = parent.join(format!(".{name}.part.{}", std::process::id()));
    std::fs::write(&spare, text).map_err(|error| FsError::from_io(&error, &spare))?;
    std::fs::rename(&spare, path).map_err(|error| {
        // Не оставляем мусор рядом с настройками, если переименовать не вышло.
        let _ = std::fs::remove_file(&spare);
        FsError::from_io(&error, path)
    })?;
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
    fn a_file_with_another_name_does_not_get_a_keys_conf_spare() {
        // `write` пишет любой файл настроек, а временное имя было прибито к
        // `keys.conf`: у чужого имени оставался бы `.keys.conf.part` рядом.
        let dir = scratch("name");
        let path = dir.join("dirs.conf");
        write(&path, "left = /tmp\n").expect("запись");
        let left: Vec<String> = std::fs::read_dir(&dir)
            .expect("каталог")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["dirs.conf".to_string()], "рядом только сам файл");
    }

    #[test]
    fn the_directory_is_never_relative_to_the_current_one() {
        // Нет `HOME` — раньше выходило `.config/total-navigator`, то есть настройки
        // писались в каталог, из которого запустили программу.
        let none = |_: &str| None;
        let path = dir_from(none);
        assert!(path.is_absolute(), "путь настроек абсолютный: {path:?}");
        let xdg = |name: &str| (name == "XDG_CONFIG_HOME").then(|| "/xdg".into());
        assert_eq!(dir_from(xdg), PathBuf::from("/xdg/total-navigator"));
        let home = |name: &str| (name == "HOME").then(|| "/home/tn".into());
        assert_eq!(
            dir_from(home),
            PathBuf::from("/home/tn/.config/total-navigator")
        );
        let override_all = |name: &str| (name == "TN_CONFIG_DIR").then(|| "/tmp/tn".into());
        assert_eq!(dir_from(override_all), PathBuf::from("/tmp/tn"), "переменная главнее");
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
