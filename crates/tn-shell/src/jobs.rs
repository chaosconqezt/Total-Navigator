//! Очередь задач: операция идёт в своём потоке, а панель остаётся живой.
//!
//! Зачем поток, а не синхронный вызов. Меню, курсор и ответ агента не должны ждать
//! многогигабайтную копию; отмена должна приходить из интерфейса, пока работа ещё идёт;
//! прогресс должен двигаться, а не появляться готовым. Всё это невозможно, если
//! `copy` вызывается прямо из обработчика клавиши. Поэтому движок `tn-fs` работает
//! в рабочем потоке, а очередь хранит три вещи: что ждёт, что идёт и чем кончилось.
//!
//! Один поток и одна задача за раз — намеренно. Параллельные копии на одном диске
//! делят головку и не ускоряют ничего, а «сколько потоков» — вопрос, который лучше
//! решать позже и по измерению, а не по вкусу.
//!
//! Отмена и прогресс — один объект (`Progress`), потому что оба нужны в одном месте:
//! внутри блока записи. Он же реализует `tn_fs::ops::Control`, поэтому движок не знает
//! ни про очередь, ни про потоки: он просто спрашивает «не пора ли встать» и говорит
//! «столько сделано».

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;

use tn_fs::ops::{self, CancelToken, ConflictPolicy, Control, OpReport, UndoPlan, UndoReport};
use tn_fs::quick::QuickView;
use tn_fs::thumb::Thumb;
use tn_fs::search::{SearchQuery, SearchReport};
use tn_fs::thumb::THUMB_MAX;
use tn_fs::FsError;

/// Сколько законченных задач помнить для `state`. Агенту нужен итог, а не архив.
const KEEP_FINISHED: usize = 16;

/// Что именно должна сделать задача. Поля копируются в задачу целиком, чтобы
/// поток не держал ссылок на `Shell` и ничего не мог испортить под ним.
/// Запрос эскиза: путь и отпечаток файла из строки панели (размер и время).
pub type ThumbRequest = (PathBuf, u64, Option<std::time::SystemTime>);

/// Ответ по эскизу: тот же отпечаток и миниатюра либо причина отказа.
pub type ThumbAnswer = (
    PathBuf,
    u64,
    Option<std::time::SystemTime>,
    Result<Thumb, FsError>,
);

#[derive(Clone, Debug)]
pub struct Work {
    pub id: u64,
    pub kind: &'static str,
    pub moving: bool,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub policy: ConflictPolicy,
    /// Удаление было в корзину: от него зависит, можно ли отменить операцию.
    pub trash: bool,
    /// Задача-отмена: вместо копии или переноса возвращает план назад.
    pub undo: Option<Box<UndoPlan>>,
    /// Счёт размера каталога: обход дерева — тоже файловая работа.
    pub measure: Option<PathBuf>,
    /// Контрольные суммы: файлы, которые надо посчитать. Работа идёт в том же
    /// потоке, поэтому гигабайт не останавливает окно.
    pub digest: Option<Vec<PathBuf>>,
    /// Поиск по маске и содержимому: обход дерева — тоже файловая работа.
    pub search: Option<SearchQuery>,
    /// Быстрый просмотр: файл, о котором надо рассказать.
    pub quick: Option<PathBuf>,
    /// Эскизы: файлы, для которых надо сделать миниатюры, и их отпечатки
    /// (размер и время правки из строки панели — без файловых вызовов).
    pub thumbs: Option<Vec<ThumbRequest>>,
    pub progress: Arc<Progress>,
}

/// Живой прогресс задачи: байты и файлы, плюс кнопка «стоп».
#[derive(Debug, Default)]
pub struct Progress {
    cancel: CancelToken,
    bytes: AtomicU64,
    files: AtomicUsize,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::SeqCst)
    }

    pub fn files(&self) -> usize {
        self.files.load(Ordering::SeqCst)
    }
}

impl Control for Progress {
    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn add_bytes(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
    }

    fn add_file(&self) {
        self.files.fetch_add(1, Ordering::SeqCst);
    }
}

/// Чем кончилась задача. `sources` возвращаются вместе с итогом: по ним `Shell`
/// знает, с какого места продолжать после конфликта.
#[derive(Clone, Debug)]
pub struct Finished {
    pub id: u64,
    pub kind: &'static str,
    pub moving: bool,
    pub sources: Vec<PathBuf>,
    /// Куда шла работа: по ней конфликт продолжается с того же каталога.
    pub destination: PathBuf,
    /// Корзина или окончательное удаление — для журнала отмены.
    pub trash: bool,
    pub result: Result<OpReport, FsError>,
    /// Итог отмены: `None` у обычных операций.
    pub undo: Option<UndoReport>,
    /// Посчитанный размер каталога: `None`, если это была не задача счёта.
    pub measure: Option<SizeReport>,
    /// Суммы файлов: `None`, если это была не задача контрольных сумм.
    pub digest: Option<DigestReport>,
    /// Итог поиска: `None`, если это была не задача поиска.
    pub search: Option<SearchReport>,
    /// Итог быстрого просмотра: `None`, если это была не эта задача.
    pub quick: Option<Result<QuickView, FsError>>,
    /// Готовые эскизы: путь, отпечаток и миниатюра (или причина отказа).
    pub thumbs: Vec<ThumbAnswer>,
}

/// Суммы одного файла в отчёте.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestEntry {
    pub path: PathBuf,
    pub checksums: tn_fs::Checksums,
}

/// Итог задачи контрольных сумм: посчитанное и то, что не открылось.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DigestReport {
    pub entries: Vec<DigestEntry>,
    pub failed: Vec<(PathBuf, String)>,
}

impl DigestReport {
    /// Строки для отчёта: по одной на файл, имя — без каталога.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .entries
            .iter()
            .map(|entry| {
                let name = entry
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| entry.path.display().to_string());
                entry.checksums.line(&name)
            })
            .collect();
        for (path, why) in &self.failed {
            lines.push(format!("ошибка  {}: {why}", path.display()));
        }
        lines
    }
}

/// Сколько весит каталог: файлов и байт. Считается в потоке задач, потому что
/// обход дерева на медленном диске — это секунды, которых у интерфейса нет.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SizeReport {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
}

/// Что сделать с задачей при отмене.
#[derive(Debug)]
pub enum Cancel {
    /// Задача шла: сигнал отправлен, движок встанет на следующем блоке, итог придёт событием.
    Stopping,
    /// Задача ещё не начиналась: убрана из очереди, итог известен сразу.
    /// В коробке — чтобы перечисление не пухло от редкого варианта.
    NeverStarted(Box<Finished>),
    /// Такой задачи среди открытых нет.
    Unknown,
}

/// Состояние текущей задачи — то, что видит интерфейс.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Current {
    pub id: u64,
    pub kind: &'static str,
    pub moving: bool,
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// Как движок исполняется. По умолчанию — настоящий `tn-fs`; тест подставляет
/// свою функцию, чтобы увидеть очередь в середине работы, а не только в конце.
pub type Runner = Box<dyn Fn(&Work) -> Result<(OpReport, Option<UndoReport>), FsError> + Send + 'static>;

fn real_runner(work: &Work) -> Result<(OpReport, Option<UndoReport>), FsError> {
    let control: &dyn Control = work.progress.as_ref();
    if let Some(path) = &work.measure {
        let (files, bytes) = ops::measure(std::slice::from_ref(path));
        let report = OpReport {
            files,
            bytes,
            ..OpReport::default()
        };
        return Ok((report, None));
    }
    if let Some(plan) = &work.undo {
        // Отмена — такая же файловая работа, как копия: тот же поток, та же
        // отмена, тот же прогресс. Поэтому она и живёт в очереди (I24).
        let report = ops::undo(plan, control)?;
        return Ok((OpReport::default(), Some(report)));
    }
    let report = if work.moving {
        ops::move_entries(&work.sources, &work.destination, work.policy, control)?
    } else {
        ops::copy(&work.sources, &work.destination, work.policy, control)?
    };
    Ok((report, None))
}

/// Что поток говорит очереди: сначала «сколько всего предстоит», потом «чем кончилось».
#[derive(Debug)]
enum Event {
    Measured {
        id: u64,
        files: usize,
        bytes: u64,
    },
    /// Итог в коробке: иначе редкое сообщение о замере распухает перечисление.
    Done(Box<Finished>),
}

struct Running {
    id: u64,
    kind: &'static str,
    moving: bool,
    progress: Arc<Progress>,
    files_total: usize,
    bytes_total: u64,
}

pub struct Jobs {
    to_worker: Option<Sender<Work>>,
    from_worker: Receiver<Event>,
    queued: VecDeque<Work>,
    running: Option<Running>,
    finished: VecDeque<Finished>,
    next_id: u64,
    paused: bool,
}

impl Default for Jobs {
    fn default() -> Self {
        Self::new(Box::new(real_runner))
    }
}

impl Jobs {
    pub fn new(runner: Runner) -> Self {
        let (to_worker, requests) = channel::<Work>();
        let (results, from_worker) = channel::<Event>();
        #[allow(clippy::expect_used)] // отказ на старте обязан быть громким
        std::thread::Builder::new()
            .name("tn-jobs".to_string())
            .spawn(move || {
                // Поток живёт, пока жива очередь: закроется отправитель — закроется и он.
                while let Ok(work) = requests.recv() {
                    // Оценка объёма — здесь же, в рабочем потоке: обход дерева
                    // в потоке интерфейса был бы вводом-выводом не на своём месте (I24).
                    let (files, bytes) = tn_fs::measure(&work.sources);
                    if results
                        .send(Event::Measured {
                            id: work.id,
                            files,
                            bytes,
                        })
                        .is_err()
                    {
                        break;
                    }
                    // Суммы — отдельная работа: файлы уже известны, и передавать
                    // их движку незачем.
                    // Быстрый просмотр: первое чтение маленького куска файла.
                    if let Some(path) = work.quick.as_ref() {
                        let view = tn_fs::quick::quick_view(path);
                        let failed = view.is_err();
                        let finished = Finished {
                            id: work.id,
                            kind: work.kind,
                            moving: false,
                            sources: vec![path.clone()],
                            destination: PathBuf::new(),
                            trash: false,
                            result: if failed {
                                Err(match &view {
                                    Err(error) => error.clone(),
                                    Ok(_) => FsError::Canceled,
                                })
                            } else {
                                Ok(OpReport {
                                    files: 1,
                                    ..OpReport::default()
                                })
                            },
                            undo: None,
                            measure: None,
                            digest: None,
                            search: None,
                            quick: Some(view),
                            thumbs: Vec::new(),
                        };
                        if results.send(Event::Done(Box::new(finished))).is_err() {
                            break;
                        }
                        continue;
                    }
                    // Эскизы: декодирование картинок — самая тяжёлая работа из
                    // «небольших», поэтому только здесь, в рабочем потоке.
                    if let Some(paths) = work.thumbs.as_ref() {
                        let mut made = Vec::with_capacity(paths.len());
                        let mut cancelled = false;
                        for (path, size, modified) in paths {
                            if work.progress.is_cancelled() {
                                cancelled = true;
                                break;
                            }
                            let thumb = tn_fs::thumb::thumbnail(path, THUMB_MAX);
                            made.push((path.clone(), *size, *modified, thumb));
                        }
                        let finished = Finished {
                            id: work.id,
                            kind: work.kind,
                            moving: false,
                            sources: paths.iter().map(|(path, _, _)| path.clone()).collect(),
                            destination: PathBuf::new(),
                            trash: false,
                            result: if cancelled {
                                Err(FsError::Canceled)
                            } else {
                                Ok(OpReport {
                                    files: made.len(),
                                    ..OpReport::default()
                                })
                            },
                            undo: None,
                            measure: None,
                            digest: None,
                            search: None,
                            quick: None,
                            thumbs: made,
                        };
                        if results.send(Event::Done(Box::new(finished))).is_err() {
                            break;
                        }
                        continue;
                    }
                    // Поиск: обход дерева целиком в рабочем потоке. Отмена — тот же
                    // `Progress`, что у операций: «стоп» в очереди останавливает и его.
                    if let Some(query) = work.search.as_ref() {
                        let control: &dyn Control = work.progress.as_ref();
                        let report = tn_fs::search::search(query, control);
                        let canceled = report.cancelled;
                        let result = if canceled {
                            Err(FsError::Canceled)
                        } else {
                            Ok(OpReport {
                                files: report.hits.len(),
                                ..OpReport::default()
                            })
                        };
                        let finished = Finished {
                            id: work.id,
                            kind: work.kind,
                            moving: false,
                            sources: work.sources,
                            destination: PathBuf::new(),
                            trash: false,
                            result,
                            undo: None,
                            measure: None,
                            digest: None,
                            search: Some(report),
                            quick: None,
                            thumbs: Vec::new(),
                        };
                        if results.send(Event::Done(Box::new(finished))).is_err() {
                            break;
                        }
                        continue;
                    }
                    let (result, undo, digest) = match work.digest.as_ref() {
                        Some(files) => {
                            let control: &dyn Control = work.progress.as_ref();
                            let mut report = DigestReport::default();
                            let mut bytes = 0u64;
                            let mut canceled = false;
                            for path in files {
                                if control.is_cancelled() {
                                    canceled = true;
                                    break;
                                }
                                match tn_fs::checksums(path) {
                                    Ok(checksums) => {
                                        bytes += checksums.size;
                                        report.entries.push(DigestEntry {
                                            path: path.clone(),
                                            checksums,
                                        });
                                    }
                                    Err(error) => report
                                        .failed
                                        .push((path.clone(), format!("{error}"))),
                                }
                            }
                            let outcome = if canceled {
                                Err(FsError::Canceled)
                            } else {
                                Ok(OpReport {
                                    files: report.entries.len(),
                                    bytes,
                                    ..OpReport::default()
                                })
                            };
                            (outcome, None, Some(report))
                        }
                        None => {
                            let (result, undo) = match runner(&work) {
                                Ok((report, undo)) => (Ok(report), undo),
                                Err(error) => (Err(error), None),
                            };
                            (result, undo, None)
                        }
                    };
                    let measure = work.measure.clone().map(|path| {
                        let (files, bytes) = match &result {
                            Ok(report) => (report.files, report.bytes),
                            Err(_) => (0, 0),
                        };
                        SizeReport { path, files, bytes }
                    });
                    let finished = Finished {
                        id: work.id,
                        kind: work.kind,
                        moving: work.moving,
                        sources: work.sources,
                        destination: work.destination,
                        trash: work.trash,
                        result,
                        undo,
                        measure,
                        digest,
                        search: None,
                        quick: None,
                        thumbs: Vec::new(),
                    };
                    if results.send(Event::Done(Box::new(finished))).is_err() {
                        break;
                    }
                }
            })
            // Очередь без рабочего потока — это менеджер, который молча ничего не
            // делает; лучше упасть на старте, чем потерять операцию в тишине.
            .expect("рабочий поток очереди");
        Self {
            to_worker: Some(to_worker),
            from_worker,
            queued: VecDeque::new(),
            running: None,
            finished: VecDeque::new(),
            next_id: 0,
            paused: false,
        }
    }

    /// Удаление в очередь: режим важен для журнала отмены (корзину вернуть можно,
    /// окончательное удаление — нет).
    pub fn enqueue_delete(&mut self, sources: Vec<PathBuf>, trash: bool) -> u64 {
        self.enqueue_work(
            "delete",
            false,
            sources,
            PathBuf::new(),
            ConflictPolicy::Ask,
            trash,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    /// Поставить задачу в очередь. Возвращает номер, по которому её видно
    /// в `state`, `status` и можно отменить.
    pub fn enqueue(
        &mut self,
        kind: &'static str,
        moving: bool,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        policy: ConflictPolicy,
    ) -> u64 {
        self.enqueue_work(
            kind,
            moving,
            sources,
            destination,
            policy,
            false,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    /// Задача «сколько весит каталог»: тот же поток и та же очередь, работа — обход.
    pub fn enqueue_measure(&mut self, path: PathBuf) -> u64 {
        self.enqueue_work(
            "size",
            false,
            vec![path.clone()],
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            Some(path),
            None,
            None,
            None,
            None,
        )
    }

    /// Задача «посчитать суммы»: файлы уже выбраны, работа — чтение в потоке.
    pub fn enqueue_digest(&mut self, files: Vec<PathBuf>) -> u64 {
        self.enqueue_work(
            "checksums",
            false,
            files.clone(),
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            None,
            Some(files),
            None,
            None,
            None,
        )
    }

    /// Задача «быстрый просмотр»: прочитать первые строки файла в потоке.
    pub fn enqueue_quick(&mut self, path: PathBuf) -> u64 {
        self.enqueue_work(
            "quick",
            false,
            vec![path.clone()],
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            None,
            None,
            None,
            Some(path),
            None,
        )
    }

    /// Задача «эскизы»: декодировать миниатюры для пачки файлов.
    pub fn enqueue_thumbs(&mut self, paths: Vec<ThumbRequest>) -> u64 {
        self.enqueue_work(
            "thumbs",
            false,
            Vec::new(),
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            None,
            None,
            None,
            None,
            Some(paths),
        )
    }

    /// Задача «поиск файлов»: обход дерева в рабочем потоке, отмена — общий `Progress`.
    pub fn enqueue_search(&mut self, query: SearchQuery) -> u64 {
        self.enqueue_work(
            "search",
            false,
            vec![query.root.clone()],
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            None,
            None,
            Some(query),
            None,
            None,
        )
    }

    /// Задача-отмена: тот же поток и та же очередь, только работа обратная —
    /// вернуть перенесённое и убрать созданное.
    pub fn enqueue_undo(&mut self, plan: UndoPlan) -> u64 {
        self.enqueue_work(
            "undo",
            false,
            Vec::new(),
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            Some(plan),
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_work(
        &mut self,
        kind: &'static str,
        moving: bool,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        policy: ConflictPolicy,
        trash: bool,
        undo: Option<UndoPlan>,
        measure: Option<PathBuf>,
        digest: Option<Vec<PathBuf>>,
        search: Option<SearchQuery>,
        quick: Option<PathBuf>,
        thumbs: Option<Vec<(PathBuf, u64, Option<std::time::SystemTime>)>>,
    ) -> u64 {
        self.next_id += 1;
        let files_total = sources.len();
        // Байты и файлы считает поток перед стартом; до этого в `current` нули —
        // честнее, чем выдуманный ноль процентов из обхода дерева в интерфейсе.
        let _ = files_total;
        let work = Work {
            id: self.next_id,
            kind,
            moving,
            sources,
            destination,
            policy,
            trash,
            undo: undo.map(Box::new),
            measure,
            digest,
            search,
            quick,
            thumbs,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    /// Отдать рабочему потоку следующую задачу, если он свободен и очередь не на паузе.
    pub fn pump(&mut self) {
        if self.paused || self.running.is_some() {
            return;
        }
        let Some(work) = self.queued.pop_front() else {
            return;
        };
        let Some(sender) = &self.to_worker else {
            return;
        };
        if sender.send(work.clone()).is_err() {
            // Поток умер: задача не потеряется молча, она станет ошибкой.
            self.finish(Finished {
                id: work.id,
                kind: work.kind,
                moving: work.moving,
                sources: work.sources.clone(),
                destination: work.destination.clone(),
                trash: work.trash,
                result: Err(FsError::Io {
                    path: None,
                    message: "очередь задач недоступна".to_string(),
                }),
                undo: None,
                measure: None,
                digest: None,
                search: None,
                quick: None,
                thumbs: Vec::new(),
            });
            return;
        }
        self.running = Some(Running {
            id: work.id,
            kind: work.kind,
            moving: work.moving,
            progress: work.progress,
            // Итог объявит поток событием `Measured`: до него в `current` нули.
            files_total: 0,
            bytes_total: 0,
        });
    }

    fn finish(&mut self, finished: Finished) {
        if self.running.as_ref().map(|running| running.id) == Some(finished.id) {
            self.running = None;
        }
        self.finished.push_back(finished);
        while self.finished.len() > KEEP_FINISHED {
            self.finished.pop_front();
        }
    }

    /// Забрать один готовый итог, если он есть.
    ///
    /// По одному — чтобы кадр окна мог разобрать очередь с бюджетом времени
    /// (`Shell::tick_budgeted`): после сотни мелких операций разбор всей пачки
    /// в одном кадре виден как рывок.
    pub fn poll_one(&mut self) -> Option<Finished> {
        loop {
            match self.from_worker.try_recv() {
                Ok(Event::Measured { id, files, bytes }) => {
                    if let Some(running) = self.running.as_mut()
                        && running.id == id
                    {
                        running.files_total = files;
                        running.bytes_total = bytes;
                    }
                    // Замер — не итог: следующий итог отдаст этот же вызов.
                    continue;
                }
                Ok(Event::Done(finished)) => {
                    self.finish((*finished).clone());
                    // Освободившееся место сразу занимает следующая задача:
                    // иначе очередь стояла бы до следующего обращения.
                    self.pump();
                    return Some(*finished);
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => return None,
            }
        }
    }

    /// Забрать всё, что уже готово. Не блокируется: это вызывается из обработки
    /// команды, а не вместо неё.
    pub fn poll(&mut self) -> Vec<Finished> {
        let mut done = Vec::new();
        while let Some(finished) = self.poll_one() {
            done.push(finished);
        }
        done
    }

    pub fn cancel(&mut self, id: u64) -> Cancel {
        if let Some(running) = &self.running
            && running.id == id
        {
            running.progress.cancel();
            return Cancel::Stopping;
        }
        if let Some(index) = self.queued.iter().position(|work| work.id == id) {
            // Индекс только что найден, но `remove` всё равно отдаёт `Option`:
            // обрабатываем честно, а не `expect`.
            let Some(work) = self.queued.remove(index) else {
                return Cancel::Unknown;
            };
            let finished = Finished {
                id: work.id,
                kind: work.kind,
                moving: work.moving,
                sources: work.sources,
                destination: work.destination,
                trash: work.trash,
                result: Ok(OpReport {
                    canceled: true,
                    ..OpReport::default()
                }),
                undo: None,
                measure: None,
                digest: None,
                // Поиск, снятый до старта, отвечает честно: обход не начинался.
                search: work.search.as_ref().map(|_| SearchReport {
                    cancelled: true,
                    ..SearchReport::default()
                }),
                quick: None,
                thumbs: Vec::new(),
            };
            self.finish(finished.clone());
            return Cancel::NeverStarted(Box::new(finished));
        }
        Cancel::Unknown
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    /// Снять паузу: следующая задача уходит в поток сразу, без ожидания команды.
    pub fn resume(&mut self) {
        self.paused = false;
        self.pump();
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Открытых задач: те, что идут, и те, что ждут.
    pub fn open(&self) -> usize {
        self.queued.len() + usize::from(self.running.is_some())
    }

    pub fn queued(&self) -> usize {
        self.queued.len()
    }

    pub fn current(&self) -> Option<Current> {
        let running = self.running.as_ref()?;
        Some(Current {
            id: running.id,
            kind: running.kind,
            moving: running.moving,
            files_done: running.progress.files(),
            files_total: running.files_total,
            bytes_done: running.progress.bytes(),
            bytes_total: running.bytes_total,
        })
    }

    /// Номера открытых задач: по ним агент отменяет и понимает, что перед ним.
    pub fn open_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.queued.iter().map(|work| work.id).collect();
        if let Some(running) = &self.running {
            ids.insert(0, running.id);
        }
        ids
    }

    pub fn finished_count(&self) -> usize {
        self.finished.len()
    }

    pub fn last_finished(&self) -> Option<&Finished> {
        self.finished.back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    fn work_dir(name: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tn-jobs-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    fn wait_idle(jobs: &mut Jobs, limit: Duration) {
        let start = Instant::now();
        while jobs.open() > 0 {
            assert!(start.elapsed() < limit, "очередь не опустела");
            jobs.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_running_job_reports_progress_and_only_then_does_it_finish() {
        // Движок стоит на воротах: пока тест их не открыл, задача идёт.
        let gate = Arc::new(AtomicBool::new(false));
        let gate_for_runner = gate.clone();
        let mut queue = Jobs::new(Box::new(move |work: &Work| {
            work.progress.add_bytes(1024);
            work.progress.add_file();
            while !gate_for_runner.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok((OpReport::default(), None))
        }));

        let dir = work_dir("running");
        let source = dir.join("one.bin");
        std::fs::write(&source, vec![0u8; 4096]).expect("источник");
        let id = queue.enqueue("copy", false, vec![source], dir.join("out"), ConflictPolicy::Ask);
        assert_eq!(id, 1);

        // Прогресс виден снаружи, пока задача ещё не кончилась.
        let start = Instant::now();
        let current = loop {
            // События забирает `poll`: «сколько всего» приходит из потока, а не
            // считается здесь, поэтому без него тест видит нули в знаменателе.
            queue.poll();
            if let Some(current) = queue.current()
                && current.files_done > 0
                && current.bytes_total > 0
            {
                break current;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "движок не начал работу");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(current.files_done, 1);
        assert_eq!(current.bytes_done, 1024, "счётчик байт двигается во время работы");
        assert_eq!(current.bytes_total, 4096, "всего байт посчитал рабочий поток");
        assert_eq!(queue.open(), 1, "задача ещё открыта");
        assert_eq!(queue.finished_count(), 0);

        gate.store(true, Ordering::SeqCst);
        wait_idle(&mut queue, Duration::from_secs(5));
        assert_eq!(queue.open(), 0);
        assert_eq!(queue.finished_count(), 1);
        assert!(queue.current().is_none(), "текущей задачи больше нет");
        assert!(queue.last_finished().expect("итог").result.is_ok());
    }

    #[test]
    fn pause_keeps_the_job_waiting_and_cancel_takes_it_out_before_it_starts() {
        let mut queue = Jobs::new(Box::new(|_: &Work| Ok((OpReport::default(), None))));
        queue.pause();
        assert!(queue.paused());

        let id = queue.enqueue(
            "move",
            true,
            vec![PathBuf::from("/tmp/a")],
            PathBuf::from("/tmp/out"),
            ConflictPolicy::Ask,
        );
        // Пауза — это «не начинать»: задача в очереди, движок её не видел.
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(queue.open(), 1);
        assert!(queue.current().is_none(), "на паузе задачи не идут");
        assert_eq!(queue.queued(), 1);
        assert_eq!(queue.finished_count(), 0);

        match queue.cancel(id) {
            Cancel::NeverStarted(finished) => {
                let report = finished.result.expect("итог известен сразу");
                assert!(report.canceled);
                assert!(report.parts_left.is_empty(), "не начатая задача не оставляет остатков");
            }
            other => panic!("ожидали снятие из очереди, получили {other:?}"),
        }
        assert_eq!(queue.open(), 0);
        assert_eq!(queue.finished_count(), 1);

        queue.resume();
        assert!(!queue.paused());
    }

    #[test]
    fn cancel_of_a_running_job_stops_the_engine_and_the_result_says_so() {
        let mut queue = Jobs::new(Box::new(|work: &Work| {
            // Настоящий движок проверяет отмену перед каждым блоком — здесь так же.
            while !work.progress.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok((
                OpReport {
                    canceled: true,
                    ..OpReport::default()
                },
                None,
            ))
        }));

        let id = queue.enqueue(
            "copy",
            false,
            vec![PathBuf::from("/tmp/a")],
            PathBuf::from("/tmp/out"),
            ConflictPolicy::Ask,
        );
        std::thread::sleep(Duration::from_millis(20));
        assert!(matches!(queue.cancel(id), Cancel::Stopping));
        wait_idle(&mut queue, Duration::from_secs(5));
        let last = queue.last_finished().expect("итог отмены");
        assert!(last.result.as_ref().expect("отмена — не ошибка движка").canceled);
        assert!(matches!(queue.cancel(999), Cancel::Unknown), "чужой номер честно неизвестен");
    }

    #[test]
    fn two_jobs_go_one_after_another_and_ids_never_repeat() {
        let mut queue = Jobs::new(Box::new(|_: &Work| Ok((OpReport::default(), None))));
        let first = queue.enqueue(
            "copy",
            false,
            vec![PathBuf::from("/tmp/a")],
            PathBuf::from("/tmp/out"),
            ConflictPolicy::Ask,
        );
        let second = queue.enqueue(
            "copy",
            false,
            vec![PathBuf::from("/tmp/b")],
            PathBuf::from("/tmp/out"),
            ConflictPolicy::Ask,
        );
        assert_ne!(first, second);
        wait_idle(&mut queue, Duration::from_secs(5));
        assert_eq!(queue.finished_count(), 2, "обе задачи дошли до конца");
    }
}
