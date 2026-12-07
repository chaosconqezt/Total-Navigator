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

/// Состояние снятия отпечатка. Ошибка чтения — отдельный исход, а не
/// «пустой каталог»: раньше `NotFound`, отказ доступа и битый путь сходились
/// в один нулевой отпечаток, и панель перечитывалась (или молчала) не по той
/// причине (R11).
#[derive(Clone, Debug, PartialEq, Eq)]
enum StampState {
    Ready {
        modified: Option<SystemTime>,
        length: u64,
        /// На Windows время изменения каталога не отражает появление и исчезновение
        /// имён, поэтому в отпечаток входит их число. На Unix хватает одного `stat`.
        #[cfg(windows)]
        entries: Option<u64>,
    },
    Missing,
    Failed,
}

/// Предел подсчёта имён на Windows: отпечаток различает «стало больше», точное
/// число не нужно, а каталог на миллион имён не должен стоить полного обхода
/// на каждый опрос вотчера (R8).
#[cfg(windows)]
const WATCH_ENTRY_CAP: u64 = 10_000;

/// Отпечаток каталога: меняется, когда в нём появляются или исчезают имена.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirStamp {
    path: PathBuf,
    state: StampState,
}

#[cfg(windows)]
fn ready_state(metadata: &std::fs::Metadata, path: &Path) -> StampState {
    let mut count = 0u64;
    match std::fs::read_dir(path) {
        Ok(read) => {
            for entry in read {
                if entry.is_ok() {
                    count += 1;
                    if count >= WATCH_ENTRY_CAP {
                        break;
                    }
                }
            }
            StampState::Ready {
                modified: metadata.modified().ok(),
                length: metadata.len(),
                entries: Some(count),
            }
        }
        Err(_) => StampState::Failed,
    }
}

#[cfg(not(windows))]
fn ready_state(metadata: &std::fs::Metadata, _path: &Path) -> StampState {
    StampState::Ready {
        modified: metadata.modified().ok(),
        length: metadata.len(),
    }
}

impl DirStamp {
    /// Снять отпечаток. Каталога нет — `Missing`: появление каталога изменит
    /// состояние, и панель перечитается. Ошибка чтения — `Failed`, не ноль.
    pub fn take(path: &Path) -> Self {
        let state = match std::fs::symlink_metadata(path) {
            Ok(metadata) => ready_state(&metadata, path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => StampState::Missing,
            Err(_) => StampState::Failed,
        };
        Self {
            path: path.to_path_buf(),
            state,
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
    /// Свежий `Failed` изменением не считается (иначе недоступный каталог
    /// перечитывал бы панель на каждый опрос), а восстановившееся чтение
    /// против сохранённого `Failed` — считается.
    pub fn differs(&self, other: &Self) -> bool {
        match (&self.state, &other.state) {
            (StampState::Failed, _) => false,
            (_, StampState::Failed) => true,
            (StampState::Ready { .. }, StampState::Ready { .. }) => self.state != other.state,
            (StampState::Missing, StampState::Missing) => false,
            _ => true,
        }
    }

    /// Переснять отпечаток после перечитывания: иначе одно и то же изменение
    /// заставило бы перечитывать панель каждый кадр. Неудавшееся снятие
    /// прежний отпечаток не затирает: он честнее ошибки.
    pub fn refresh(&mut self) {
        let fresh = Self::take(&self.path);
        if fresh.state != StampState::Failed {
            *self = fresh;
        }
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
    fn an_unreadable_stamp_is_not_a_change_and_refresh_keeps_the_last_good_one() {
        // Путь сквозь обычный файл: stat даёт ошибку не-NotFound — это Failed,
        // а не «каталог пуст». Ошибка сама по себе панель не дёргает, refresh
        // хороший отпечаток не затирает, а вернувшееся чтение видно (R11).
        let dir = dir("unreadable");
        let file = dir.join("plain.txt");
        std::fs::write(&file, b"x").expect("файл");
        let failed = DirStamp::take(&file.join("sub"));
        assert!(!failed.changed(), "нечитаемый отпечаток — не изменение");
        let ready = DirStamp::take(&dir);
        assert!(ready.differs(&failed), "восстановившееся чтение видно");
        assert!(!failed.differs(&ready), "ошибка сама по себе панель не дёргает");
        let mut stamp = DirStamp::take(&dir);
        let before = stamp.state.clone();
        stamp.path = file.join("sub");
        stamp.refresh();
        assert_eq!(stamp.state, before, "refresh не затирает отпечаток ошибкой");
        let _ = std::fs::remove_dir_all(&dir);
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
