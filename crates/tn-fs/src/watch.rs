//! Наблюдение за каталогом: панель видит чужой файл, не дожидаясь `F2`.
//!
//! `inotify`/`ReadDirectoryChangesW` тянут зависимость и поток событий, а нужно одно:
//! заметить изменение и перечитать каталог **тем же путём**, что `F2` (поколение — I3,
//! чтение не в потоке интерфейса — I24). Поэтому сравнивается отпечаток: время
//! изменения и размер записи, на Windows ещё и число имён (там mtime каталога не
//! обновляется при появлении и удалении). На Unix это один `stat`, а не второй
//! `read_dir`: дёшево, значит можно спрашивать часто. Не видно: правку содержимого и
//! вложенные каталоги (у них свой отпечаток) — для списка имён этого достаточно.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Отпечаток каталога: меняется, когда в нём появляются или исчезают имена.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    length: u64,
    /// На Windows время изменения каталога не отражает появление и исчезновение
    /// имён, поэтому в отпечаток входит их число. На Unix хватает одного `stat`.
    #[cfg(windows)]
    entries: Option<u64>,
}

impl DirStamp {
    /// Снять отпечаток. Каталога нет — отпечаток «пустой»: появление каталога
    /// изменит его, и панель перечитается.
    pub fn take(path: &Path) -> Self {
        let metadata = std::fs::symlink_metadata(path).ok();
        let modified = metadata.as_ref().and_then(|meta| meta.modified().ok());
        let length = metadata.as_ref().map(|meta| meta.len()).unwrap_or(0);
        #[cfg(windows)]
        let entries = std::fs::read_dir(path)
            .ok()
            .map(|read| read.flatten().count() as u64);
        Self {
            path: path.to_path_buf(),
            modified,
            length,
            #[cfg(windows)]
            entries,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Изменился ли каталог после снимка.
    pub fn changed(&self) -> bool {
        Self::take(&self.path).differs(self)
    }

    /// Отличается ли от другого снимка. Сравнение двух готовых отпечатков, без
    /// диска: так проверяет зонд, снявший снимок в стороне от потока интерфейса.
    pub fn differs(&self, other: &Self) -> bool {
        #[cfg(windows)]
        {
            self.modified != other.modified
                || self.length != other.length
                || self.entries != other.entries
        }
        #[cfg(not(windows))]
        {
            self.modified != other.modified || self.length != other.length
        }
    }

    /// Переснять отпечаток после перечитывания: иначе одно и то же изменение
    /// заставило бы перечитывать панель каждый кадр.
    pub fn refresh(&mut self) {
        *self = Self::take(&self.path);
    }
}

/// Отпечаток каталога, снятый **не** в потоке интерфейса.
/// `DirStamp::take` — обращение к диску (`stat`, на Windows ещё `read_dir`); раз в `WATCH_EVERY` в потоке
/// интерфейса это заметный рывок на сетевом томе (I24). Снимает отдельный поток: интерфейс только просит
/// и забирает готовый ответ — две отправки по каналу, без единого `stat` у себя. Очередь просьб не
/// копится: важна последняя.
pub struct WatchProbe {
    /// `None` только в `Drop`: закрытый канал и есть команда «заканчивай».
    requests: Option<std::sync::mpsc::Sender<PathBuf>>,
    answers: std::sync::mpsc::Receiver<DirStamp>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl WatchProbe {
    pub fn spawn() -> Self {
        let (requests, request_rx) = std::sync::mpsc::channel::<PathBuf>();
        let (answer_tx, answers) = std::sync::mpsc::channel::<DirStamp>();
        let worker = std::thread::spawn(move || {
            while let Ok(mut path) = request_rx.recv() {
                // Последняя просьба важнее прошлых: каталог уже мог смениться.
                while let Ok(newer) = request_rx.try_recv() {
                    path = newer;
                }
                if answer_tx.send(DirStamp::take(&path)).is_err() {
                    break;
                }
            }
        });
        Self {
            requests: Some(requests),
            answers,
            worker: Some(worker),
        }
    }

    /// Попросить снять отпечаток. Диска здесь нет — только канал.
    /// `false` — поток уже закрыт (тогда проверка живёт только через `watch_now`).
    pub fn ask(&self, path: &Path) -> bool {
        match &self.requests {
            Some(requests) => requests.send(path.to_path_buf()).is_ok(),
            None => false,
        }
    }

    /// Забрать готовый отпечаток, если поток успел. Самая свежая — последняя.
    pub fn poll(&self) -> Option<DirStamp> {
        let mut last = None;
        while let Ok(stamp) = self.answers.try_recv() {
            last = Some(stamp);
        }
        last
    }
}

impl Drop for WatchProbe {
    fn drop(&mut self) {
        // Сначала закрываем канал просьб: поток выйдет из `recv`, а не повиснет.
        self.requests = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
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
