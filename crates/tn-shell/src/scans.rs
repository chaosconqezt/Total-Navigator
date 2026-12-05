//! Чтение каталогов вне потока интерфейса.
//!
//! Панель не имеет права звать `read_dir` сама (I24): на сетевой папке это замирание
//! окна, а на быстрой файловый вызов всё равно не на своём месте. Чтение идёт в
//! отдельном потоке, панель получает готовый список. Поколения (I3) живут здесь, но
//! принадлежат оболочке: пул — только труба, он возвращает ответ вместе с поколением
//! запроса, а чей ответ свежее, решает `Shell::apply_scans` — только она знает, куда
//! смотрит панель. Скан, которого никто не ждёт, — норма.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use tn_core::entry::FileEntry;
use tn_fs::{CancelToken, FsError};

/// Как читается каталог: партиями, `emit(элементы, последняя)`. По умолчанию — настоящий `tn-fs`;
/// тест подставляет свою функцию, чтобы уйти с каталога до ответа, проверить поколения и получать
/// партии тогда, когда их хочет тест, а не когда успел диск.
pub type Scanner = Box<
    dyn Fn(&Path, &mut dyn FnMut(Vec<FileEntry>, bool) -> bool) -> Result<(), FsError>
        + Send
        + 'static,
>;

struct Request {
    path: PathBuf,
    epoch: u64,
    /// Ветка: вместо одного каталога — все файлы вложенных.
    branch: bool,
    /// Дерево: только непосредственные дочерние каталоги.
    tree: bool,
    /// Отмена устаревшего запроса: не только отбросить ответ, но и прекратить обход.
    cancel: CancelToken,
}

/// Одна партия прочитанного: `last` — чтение каталога закончено.
#[derive(Clone, Debug)]
pub struct Batch {
    pub entries: Vec<FileEntry>,
    pub last: bool,
    /// Каталоги, которые не прочитались при обходе ветки: путь от корня и причина.
    /// Пусто у обычного чтения одного каталога: там отказ — это `Err`, а не тишина.
    pub failed: Vec<(PathBuf, String)>,
    /// `Some` только для скана непосредственных каталогов дерева.
    pub directories: Option<Vec<PathBuf>>,
}

/// Готовый ответ: путь, поколение запроса и партия (или ошибка чтения).
pub struct Answer {
    pub path: PathBuf,
    pub epoch: u64,
    pub tree: bool,
    pub result: Result<Batch, FsError>,
}

impl Answer {
    /// Партия целиком — для тестов и для пула.
    pub fn batch(path: PathBuf, epoch: u64, entries: Vec<FileEntry>, last: bool) -> Self {
        Self {
            path,
            epoch,
            tree: false,
            result: Ok(Batch {
                entries,
                last,
                failed: Vec::new(),
                directories: None,
            }),
        }
    }

    /// Партия с непрочитанными каталогами — ветка, где часть дерева закрыта.
    pub fn batch_with_failed(
        path: PathBuf,
        epoch: u64,
        entries: Vec<FileEntry>,
        failed: Vec<(PathBuf, String)>,
    ) -> Self {
        Self {
            path,
            epoch,
            tree: false,
            result: Ok(Batch {
                entries,
                last: true,
                failed,
                directories: None,
            }),
        }
    }
}

pub struct ScanPool {
    to_worker: Option<Sender<Request>>,
    from_worker: Receiver<Answer>,
}

/// Чтение настоящих каталогов — так пул создаёт оболочка; тестам нужен `default` с тем же
/// читателем, но без требования `Result`.
#[cfg(test)]
impl Default for ScanPool {
    fn default() -> Self {
        Self::new(Box::new(scan_real))
    }
}

/// Читатель настоящих каталогов: партиями, как `tn_fs::scan_dir_batched`.
fn scan_real(
    path: &Path,
    emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool,
) -> Result<(), FsError> {
    tn_fs::scan_dir_batched(path, emit)
}

impl ScanPool {
    /// Пул с настоящим читателем — так его создаёт оболочка. Отказ потока на старте — ошибка
    /// `Shell::new`, а не паника: паника в продакшене запрещена (§7).
    pub fn production() -> Result<Self, FsError> {
        Self::start(Box::new(scan_real))
    }

    /// Пул с подставленным читателем — тестам; без потока тест не имеет смысла.
    #[cfg(test)]
    pub fn new(scanner: Scanner) -> Self {
        Self::start(scanner).expect("поток чтения каталогов")
    }

    /// Без потока чтения панели не наполнятся никогда — отказ `spawn` возвращается ошибкой.
    fn start(scanner: Scanner) -> Result<Self, FsError> {
        let (to_worker, requests) = channel::<Request>();
        let (answers, from_worker) = channel::<Answer>();
        std::thread::Builder::new()
            .name("tn-scans".to_string())
            .spawn(move || {
                // Поток живёт, пока жива оболочка: закроется отправитель — выйдет и он.
                while let Ok(request) = requests.recv() {
                    let Request {
                        path,
                        epoch,
                        branch,
                        tree,
                        cancel,
                    } = request;
                    if tree {
                        let result =
                            tn_fs::scan_child_directories(&path).map(|directories| Batch {
                                entries: Vec::new(),
                                last: true,
                                failed: Vec::new(),
                                directories: Some(directories),
                            });
                        let _ = answers.send(Answer {
                            path,
                            epoch,
                            tree: true,
                            result,
                        });
                        continue;
                    }
                    // Ветка читается целиком, одной партией: обход вложенных
                    // каталогов — одна задача, а не поток партий.
                    if branch {
                        let result = tn_fs::scan_branch_with_control(
                            &path,
                            &cancel,
                            tn_fs::MAX_BRANCH_ENTRIES,
                        )
                        .map(|scan| Batch {
                            entries: scan.entries,
                            last: true,
                            failed: scan.failed,
                            directories: None,
                        });
                        let _ = answers.send(Answer {
                            path,
                            epoch,
                            tree: false,
                            result,
                        });
                        continue;
                    }
                    // Партии уходят по мере чтения: панель получает первую, не
                    // дожидаясь конца каталога. Если приёмник закрылся, обход
                    // прекращается на середине.
                    let mut emit = |batch: Vec<FileEntry>, last: bool| {
                        if cancel.is_cancelled() {
                            return false;
                        }
                        answers
                            .send(Answer {
                                path: path.clone(),
                                epoch,
                                tree: false,
                                result: Ok(Batch {
                                    entries: batch,
                                    last,
                                    failed: Vec::new(),
                                    directories: None,
                                }),
                            })
                            .is_ok()
                    };
                    let result = match scanner(&path, &mut emit) {
                        Err(error) => Some(error),
                        Ok(()) if cancel.is_cancelled() => Some(FsError::Canceled),
                        Ok(()) => None,
                    };
                    if let Some(error) = result {
                        // Ошибка, включая устаревший обход, закрывает запись запроса.
                        let _ = answers.send(Answer {
                            path,
                            epoch,
                            tree: false,
                            result: Err(error),
                        });
                    }
                }
            })
            .map_err(|error| FsError::Io {
                path: None,
                message: format!("поток чтения каталогов не запущен: {error}"),
            })?;
        Ok(Self {
            to_worker: Some(to_worker),
            from_worker,
        })
    }

    /// Попросить прочитать каталог под поколением `epoch`. Ответ придёт в `poll`.
    pub fn request(&mut self, path: PathBuf, epoch: u64) {
        self.request_mode(path, epoch, false);
    }

    /// То же, но с выбором режима: обычный каталог или ветка (`Ctrl+B`).
    pub fn request_mode(&mut self, path: PathBuf, epoch: u64, branch: bool) {
        self.request_mode_cancelable(path, epoch, branch, CancelToken::new());
    }

    /// То же, но оболочка может остановить работу, когда панель/вкладка меняется.
    pub fn request_mode_cancelable(
        &mut self,
        path: PathBuf,
        epoch: u64,
        branch: bool,
        cancel: CancelToken,
    ) {
        self.send_request(path, epoch, branch, false, cancel);
    }

    /// Прочитать непосредственные дочерние каталоги одного узла дерева.
    pub fn request_tree(&mut self, path: PathBuf, epoch: u64) {
        self.send_request(path, epoch, false, true, CancelToken::new());
    }

    fn send_request(
        &mut self,
        path: PathBuf,
        epoch: u64,
        branch: bool,
        tree: bool,
        cancel: CancelToken,
    ) {
        if let Some(sender) = &self.to_worker {
            let _ = sender.send(Request {
                path,
                epoch,
                branch,
                tree,
                cancel,
            });
        }
    }

    /// Забрать один готовый ответ, если он есть. По одному — потому что кадр окна разбирает партии с
    /// бюджетом времени (`Shell::tick_budgeted`): каталог в 50 тыс. файлов приносит десятки партий, и
    /// разбирать их все в одном кадре значит заморозить окно.
    pub fn poll_one(&mut self) -> Option<Answer> {
        match self.from_worker.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Забрать всё, что уже прочитано. Не блокируется.
    pub fn poll(&mut self) -> Vec<Answer> {
        let mut answers = Vec::new();
        while let Some(answer) = self.poll_one() {
            answers.push(answer);
        }
        answers
    }
}

/// Годится ли ответ: поколение, под которым его просили, всё ещё текущее для панели (это и есть
/// правило I3 — отдельной функцией, чтобы его было видно и легко сломать тестом).
/// Про путь пул молчит намеренно: при переходе (`cd`) панель переезжает только в момент
/// применения ответа, поэтому «путь ответа равен пути панели» — правило оболочки, а не чтения
/// (`Shell::apply_scans`).
pub fn accepts(answer_epoch: u64, current_epoch: u64) -> bool {
    answer_epoch == current_epoch
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    fn wait_answer(pool: &mut ScanPool, limit: Duration) -> Vec<Answer> {
        let start = Instant::now();
        loop {
            let answers = pool.poll();
            if !answers.is_empty() {
                return answers;
            }
            assert!(start.elapsed() < limit, "скан не ответил");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn entry(path: &Path, name: &str) -> FileEntry {
        FileEntry::new(
            path.join(name),
            tn_core::entry::EntryKind::File,
            1,
            None,
            None,
        )
    }

    #[test]
    fn the_answer_comes_back_with_the_generation_it_was_asked_under() {
        let mut pool = ScanPool::new(Box::new(
            |path: &Path, emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool| {
                emit(vec![entry(path, "a.txt")], true);
                Ok(())
            },
        ));
        pool.request(PathBuf::from("/tmp/demo"), 7);
        let answers = wait_answer(&mut pool, Duration::from_secs(5));
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].epoch, 7, "поколение не теряется по дороге");
        assert_eq!(answers[0].path, PathBuf::from("/tmp/demo"));
        let Ok(batch) = &answers[0].result else {
            panic!("ожидалась партия, пришла ошибка");
        };
        assert_eq!(batch.entries.len(), 1);
        assert!(batch.last, "конец чтения объявлен");
    }

    #[test]
    fn batches_come_out_of_the_scanner_one_by_one() {
        // Двухфазная выдача: первая партия видна сразу, остальные — по мере обхода.
        let mut pool = ScanPool::new(Box::new(
            |path: &Path, emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool| {
                emit(vec![entry(path, "first.txt")], false);
                emit(vec![entry(path, "second.txt")], false);
                emit(Vec::new(), true);
                Ok(())
            },
        ));
        pool.request(PathBuf::from("/tmp/many"), 3);
        let deadline = Instant::now();
        let mut batches: Vec<(usize, bool)> = Vec::new();
        while Instant::now().duration_since(deadline) < Duration::from_secs(5) && batches.len() < 3
        {
            for answer in pool.poll() {
                let Ok(batch) = answer.result else {
                    panic!("ожидалась партия, пришла ошибка");
                };
                batches.push((batch.entries.len(), batch.last));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            batches,
            vec![(1, false), (1, false), (0, true)],
            "{batches:?}"
        );
    }

    #[test]
    fn a_read_error_arrives_as_an_answer_and_closes_the_request() {
        let mut pool = ScanPool::new(Box::new(
            |path: &Path, _emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool| {
                Err(FsError::from_io(
                    &std::io::Error::new(std::io::ErrorKind::NotFound, "нет"),
                    path,
                ))
            },
        ));
        pool.request(PathBuf::from("/tmp/gone"), 1);
        let answers = wait_answer(&mut pool, Duration::from_secs(5));
        assert_eq!(answers.len(), 1);
        assert!(answers[0].result.is_err(), "ошибка не теряется");
    }

    #[test]
    fn a_cancelled_branch_scan_returns_an_answer_so_its_request_closes() {
        let path = std::env::temp_dir().join(format!("tn-scan-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        let mut pool = ScanPool::new(Box::new(|_, _| Ok(())));
        let cancel = CancelToken::new();
        cancel.cancel();
        pool.request_mode_cancelable(path.clone(), 3, true, cancel);
        let answers = wait_answer(&mut pool, Duration::from_secs(5));
        assert_eq!(answers.len(), 1);
        assert!(matches!(answers[0].result, Err(FsError::Canceled)));
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn canceling_a_running_scan_stops_delivery_and_closes_its_request() {
        let started = Arc::new(AtomicBool::new(false));
        let started_in_worker = started.clone();
        let gate = Arc::new(AtomicBool::new(false));
        let gate_in_worker = gate.clone();
        let mut pool = ScanPool::new(Box::new(
            move |path: &Path, emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool| {
                started_in_worker.store(true, Ordering::SeqCst);
                while !gate_in_worker.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                emit(vec![entry(path, "stale.txt")], true);
                Ok(())
            },
        ));
        let cancel = CancelToken::new();
        pool.request_mode_cancelable(PathBuf::from("/tmp/stale"), 4, false, cancel.clone());
        let start = Instant::now();
        while !started.load(Ordering::SeqCst) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "worker did not start"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        cancel.cancel();
        gate.store(true, Ordering::SeqCst);
        let answers = wait_answer(&mut pool, Duration::from_secs(5));
        assert_eq!(answers.len(), 1);
        assert!(matches!(answers[0].result, Err(FsError::Canceled)));
    }

    #[test]
    fn a_slow_scan_does_not_hold_the_caller() {
        // Пул не блокирует: запрос ушёл, ответ придёт, когда прочитается.
        let gate = Arc::new(AtomicBool::new(false));
        let gate_for_scanner = gate.clone();
        let mut pool = ScanPool::new(Box::new(
            move |_: &Path, emit: &mut dyn FnMut(Vec<FileEntry>, bool) -> bool| {
                while !gate_for_scanner.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                emit(Vec::new(), true);
                Ok(())
            },
        ));
        pool.request(PathBuf::from("/tmp/slow"), 1);
        // Пока скан не отпущен, ответов нет — и это не ошибка.
        std::thread::sleep(Duration::from_millis(20));
        assert!(pool.poll().is_empty(), "незаконченный скан не отвечает");

        gate.store(true, Ordering::SeqCst);
        let answers = wait_answer(&mut pool, Duration::from_secs(5));
        assert_eq!(answers[0].epoch, 1);
    }

    #[test]
    fn only_the_current_generation_is_accepted() {
        // Правило I3 в чистом виде: ответ на прошлое поколение отбрасывается.
        assert!(accepts(3, 3));
        assert!(!accepts(2, 3), "старое поколение не применяется");
        assert!(
            !accepts(0, 1),
            "самый первый ответ тоже подчиняется правилу"
        );
    }
}
