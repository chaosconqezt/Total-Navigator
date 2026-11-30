//! Наблюдение за каталогом: панель видит чужой файл, не дожидаясь `F2`.
//!
//! Настоящий `inotify`/`ReadDirectoryChangesW` тянет зависимость и поток событий, а
//! нам нужно одно: заметить, что каталог изменился, и перечитать его **тем же путём**,
//! что `F2` (поколение — I3, чтение не в потоке интерфейса — I24). Поэтому наблюдатель
//! сравнивает отпечаток каталога: время изменения и размер записи. Это один `stat`,
//! а не второй `read_dir`: дешевле — значит, можно спрашивать часто.
//!
//! Чего отпечаток не видит: правку содержимого файла и изменение вложенных каталогов
//! (у них свой отпечаток). Для списка панели этого достаточно — она показывает имена,
//! а не содержимое.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Отпечаток каталога: меняется, когда в нём появляются или исчезают имена.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    length: u64,
}

impl DirStamp {
    /// Снять отпечаток. Каталога нет — отпечаток «пустой»: появление каталога
    /// изменит его, и панель перечитается.
    pub fn take(path: &Path) -> Self {
        let metadata = std::fs::symlink_metadata(path).ok();
        let modified = metadata.as_ref().and_then(|meta| meta.modified().ok());
        let length = metadata.as_ref().map(|meta| meta.len()).unwrap_or(0);
        Self {
            path: path.to_path_buf(),
            modified,
            length,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Изменился ли каталог после снимка.
    pub fn changed(&self) -> bool {
        let now = Self::take(&self.path);
        now.modified != self.modified || now.length != self.length
    }

    /// Переснять отпечаток после перечитывания: иначе одно и то же изменение
    /// заставило бы перечитывать панель каждый кадр.
    pub fn refresh(&mut self) {
        *self = Self::take(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-watch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    #[test]
    fn a_quiet_directory_keeps_the_same_stamp() {
        let path = dir("quiet");
        let stamp = DirStamp::take(&path);
        assert!(!stamp.changed(), "ничего не менялось");
        assert_eq!(stamp.path(), path.as_path());
    }

    #[test]
    fn a_new_file_changes_the_stamp() {
        let path = dir("new");
        let stamp = DirStamp::take(&path);
        std::fs::write(path.join("appeared.txt"), b"x").expect("файл");
        assert!(stamp.changed(), "появление имени видно");
    }

    #[test]
    fn a_removed_file_changes_the_stamp() {
        let path = dir("gone");
        std::fs::write(path.join("gone.txt"), b"x").expect("файл");
        let stamp = DirStamp::take(&path);
        std::fs::remove_file(path.join("gone.txt")).expect("удаление");
        assert!(stamp.changed(), "исчезновение имени видно");
    }

    #[test]
    fn a_refreshed_stamp_is_quiet_again() {
        let path = dir("refresh");
        let mut stamp = DirStamp::take(&path);
        std::fs::write(path.join("once.txt"), b"x").expect("файл");
        assert!(stamp.changed());
        stamp.refresh();
        assert!(!stamp.changed(), "после перечитывания тот же отпечаток");
    }

    #[test]
    fn a_missing_directory_appears_in_the_stamp() {
        let path = std::env::temp_dir().join(format!("tn-watch-{}-later", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let stamp = DirStamp::take(&path);
        assert!(!stamp.changed(), "каталога нет — и меняться нечему");
        std::fs::create_dir_all(&path).expect("каталог");
        assert!(stamp.changed(), "появление каталога видно");
        let _ = std::fs::remove_dir_all(&path);
    }
}
