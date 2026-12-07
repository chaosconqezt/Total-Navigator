//! Очередь задач: операция идёт в своём потоке, а панель остаётся живой.
//!
//! Синхронный вызов из обработчика клавиши не годится: меню, курсор и ответ агента
//! ждали бы многогигабайтную копию, отмена не могла бы прийти из интерфейса, прогресс
//! появлялся бы готовым. Поэтому движок работает в рабочем потоке, а очередь хранит три
//! вещи: что ждёт, что идёт и чем кончилось. Один поток и одна задача за раз —
//! намеренно: параллельные копии на одном диске делят головку. Отмена и прогресс — один
//! объект (`Progress`, он же `tn_fs::ops::Control`), поэтому движок не знает ни про
//! очередь, ни про потоки: спрашивает «не пора ли встать» и говорит «столько сделано».

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use tn_fs::FsError;
use tn_fs::ops::{self, CancelToken, ConflictPolicy, Control, OpReport};
use tn_fs::quick::QuickView;
use tn_fs::search::{SearchQuery, SearchReport};
use tn_fs::thumb::THUMB_MAX;
use tn_fs::thumb::Thumb;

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

/// Предупреждение о нехватке свободного места до начала записи.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowSpace {
    pub needed: u64,
    pub available: u64,
}

/// Функция опроса свободного места целевого каталога (по умолчанию — `tn_platform::disk::free_space`
/// ближайшего существующего предка назначения; в тестах подменяется без заполнения настоящего диска).
pub type FreeSpaceFn = Arc<dyn Fn(&std::path::Path) -> Option<u64> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct Work {
    pub id: u64,
    pub kind: &'static str,
    pub moving: bool,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub policy: ConflictPolicy,
    /// Снимок назначения из диалога конфликта: ответ «заменить» относится к тому, что человек
    /// видел. У обычной задачи пусто.
    pub seen: Option<tn_fs::ops::Snapshot>,
    /// Человек уже подтвердил продолжение при нехватке места (или это хвост после конфликта).
    pub ignore_space: bool,
    /// Удаление было в корзину (`F8`) или окончательное (`Shift+Delete`).
    pub trash: bool,
    /// Корзина оболочки (в тестах/протоколе может быть отдельной); `None` — системная из окружения.
    pub trash_roots: Option<tn_fs::trashbin::Roots>,
    /// Удаление идёт по снимкам, снятым **в момент выбора**: по пути, который выбрал человек,
    /// К моменту удаления может оказаться другой элемент (`FS-SAFETY.md` §3).
    /// Подтверждённые к удалению элементы: запись и, для каталога, всё дерево.
    pub exact: Option<Vec<tn_fs::Confirmed>>,
    /// **Источники** передачи по снимкам, снятым в момент выбора: пока задача ждёт в очереди или
    /// висит на конфликте, по тому же пути может оказаться другой файл — перенос унёс бы его
    /// `None` — задача поставлена без снимков (протокол, отчёт).
    pub confirmed: Option<Vec<tn_fs::Confirmed>>,
    /// Счёт размера каталога: обход дерева — тоже файловая работа.
    pub measure: Option<PathBuf>,
    /// Контрольные суммы: файлы, которые надо посчитать. Работа идёт в том же
    /// потоке, поэтому гигабайт не останавливает окно.
    pub digest: Option<Vec<PathBuf>>,
    /// Поиск по маске и содержимому: обход дерева — тоже файловая работа.
    pub search: Option<SearchQuery>,
    /// Быстрый просмотр: файл, о котором надо рассказать.
    pub quick: Option<PathBuf>,
    /// Работа с текстовым итогом (окно отчёта): так уходят из потока интерфейса двери,
    /// которые читают содержимое файлов — сравнение, проверка `.sfv`, разбиение и склейка.
    pub report: Option<ReportWork>,
    /// Эскизы: файлы, для которых надо сделать миниатюры, и их отпечатки
    /// (размер и время правки из строки панели — без файловых вызовов).
    pub thumbs: Option<Vec<ThumbRequest>>,
    /// Поиск одинаковых файлов: кандидаты и режим подтверждения. Чтение — здесь,
    /// в рабочем потоке: отчёт по тысяче файлов не имеет права идти в потоке окна.
    pub dupes: Option<DupeWork>,
    /// Пары копирования по сравнению (FM-107): явные назначения вместо каталога.
    pub pairs: Option<Vec<tn_fs::ops::CopyPair>>,
    /// Сравнение источника с назначением (FM-107): только чтение, итог — список.
    pub compare: Option<CompareWork>,
    /// Проверять ли копию после записи: опция, снятая с оболочки в момент постановки.
    /// В задаче, а не в настройке очереди: пока задача ждёт, человек может переключить опцию, а
    /// работа обязана идти так, как было решено при постановке.
    pub verify: tn_fs::ops::VerifyMode,
    pub progress: Arc<Progress>,
}

/// Задача «найти одинаковые файлы»: кандидаты из панели и кэш свёрток, который
/// возвращается назад — кэш живёт в памяти сессии (`HashCache`), а работу делает другой поток.
#[derive(Clone, Debug)]
pub struct DupeWork {
    pub paths: Vec<PathBuf>,
    pub confirm: tn_fs::dupes::Confirm,
    pub cache: tn_fs::dupes::HashCache,
}

/// Задача сравнения источника с назначением (FM-107): параметры целиком, поток
/// не держит ссылок на `Shell`.
#[derive(Clone, Debug)]
pub struct CompareWork {
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub content: bool,
}

/// Итог сравнения: отчёт движка целиком — оболочка строит по нему список.
#[derive(Clone, Debug)]
pub struct CompareDone {
    pub report: tn_fs::treecompare::TreeCompareReport,
}

/// Итог поиска одинаковых файлов вместе с обновлённым кэшем.
#[derive(Clone, Debug)]
pub struct DupeDone {
    pub report: tn_fs::dupes::DupeReport,
    pub cache: tn_fs::dupes::HashCache,
}

/// Какая работа с отчётом заказана. Параметры копируются в задачу целиком — поток не держит
/// ссылок на `Shell`. Аудит 011, A4: эти двери читали файлы прямо в обработчике команды,
/// то есть в потоке окна (I24).
#[derive(Clone, Debug)]
pub enum ReportWork {
    /// «Сравнить по содержимому…»: файл под курсором левой панели против файла правой.
    Compare { left: PathBuf, right: PathBuf },
    /// «Проверить CRC-суммы…»: файл-список `.sfv`.
    Verify(PathBuf),
    /// «Разбить файл…»: путь и размер части в байтах (строка поля уже разобрана).
    Split {
        shot: tn_fs::ops::Snapshot,
        part: u64,
        /// Удалить исходник после успешного разрезания (A14): выбор диалога,
        /// по умолчанию `false` — разрезание само по себе исходник не трогает.
        delete_source: bool,
    },
    /// «Собрать файлы…»: часть под курсором, с неё и идём.
    Join(tn_fs::ops::Snapshot),
    /// Снимок каталога: снять и записать, или сравнить с записанным.
    ///
    /// Обе половины в очереди, а не в двери: обход дерева в потоке окна — это тот же
    /// ввод-вывод не на своём месте (I24).
    Snapshot {
        /// Каталог, с которого снимаем или с которым сравниваем.
        root: PathBuf,
        /// Имя снимка. Пусто — «снять под ближайшим свободным», не пусто — «сравнить» или
        /// «перезаписать» (решает `save`).
        name: String,
        /// `true` — сравнить с сохранённым снимком; `false` — снять новый.
        compare: bool,
        /// Сверять содержимое у файлов, совпавших по мете (дорого, только по требованию).
        verify_content: bool,
        /// Перезаписать существующий снимок при съёмке.
        save: bool,
    },
    /// «Сравнить каталоги»: две панели; рекурсия и скрытие одинаковых — отдельные пункты.
    CompareDirs {
        left: PathBuf,
        right: PathBuf,
        recursive: bool,
        hide_same: bool,
    },
    /// Загрузить файл отметок в worker; ответ привязан к панели, вкладке и поколению списка.
    ReadSelection {
        source: PathBuf,
        side: crate::Side,
        tab_index: usize,
        location: PathBuf,
        epoch: u64,
    },
    /// Вернуть конкретные записи корзины в worker; отмена проверяется между целями.
    TrashRestore {
        targets: Vec<tn_fs::trashcan::RestoreTarget>,
        /// GUI показывает стандартный диалог; headless забирает тот же отчёт по ID.
        dialog: bool,
    },
    /// Прочитать файл для F4 вне UI-потока; поколение защищает от устаревшего ответа.
    EditorOpen { request_id: u64 },
    /// Записать небольшой список путей/колонок без файлового I/O в UI-потоке.
    WriteFile {
        target: PathBuf,
        text: String,
        kind: &'static str,
        items: usize,
    },
    /// Ветка по отмеченным каталогам: обход выполняется в worker, результат применится только
    /// если панель и вкладка всё ещё те же.
    BranchSelected {
        side: crate::Side,
        tab_index: usize,
        location: PathBuf,
        roots: Vec<PathBuf>,
        /// Отмеченные корни, которые оболочка не материализовала из-за бюджета.
        roots_omitted: usize,
    },
}

/// Данные ветки, прочитанные в worker; привязка к вкладке защищает от устаревшего ответа.
#[derive(Clone, Debug)]
pub struct BranchDone {
    pub side: crate::Side,
    pub tab_index: usize,
    pub location: PathBuf,
    pub entries: Vec<tn_core::entry::FileEntry>,
    pub failed: Vec<(PathBuf, String)>,
}

/// Результат чтения списка отметок, вместе с привязкой к исходному состоянию панели.
#[derive(Clone, Debug)]
pub struct SelectionDone {
    pub side: crate::Side,
    pub tab_index: usize,
    pub location: PathBuf,
    pub epoch: u64,
    pub paths: Vec<PathBuf>,
}

/// Файл правки, прочитанный worker; `Arc` делает кэш завершённой задачи дешёвым.
#[derive(Clone, Debug)]
pub struct EditorReadDone {
    pub request_id: u64,
    pub path: PathBuf,
    pub file: Arc<tn_fs::textfile::TextFile>,
    pub readonly: bool,
}

/// Итог работы с отчётом: что показать и что поменялось на диске.
#[derive(Clone, Debug)]
pub struct ReportDone {
    pub title: String,
    pub body: String,
    pub context: Option<String>,
    /// Показать окно отчёта (`false` у разбиения и склейки — их итог виден в панели и `last_op`).
    pub dialog: bool,
    /// Диск изменился — панели перечитываются.
    pub refresh: bool,
    /// Запись в `last_op`: вид операции и число элементов.
    pub last_op: Option<(&'static str, usize)>,
    /// Итог операции, если она что-то меняла на диске: разбиение и склейка отвечают им же, что и
    /// копия. Раньше здесь был только счётчик, и «прервано посреди» терялось.
    pub report: Option<OpReport>,
    /// Данные для панели «ветка по отмеченным» — не пользовательский текстовый отчёт.
    pub branch: Option<BranchDone>,
    /// Данные фоновой загрузки файла отметок.
    pub selection: Option<SelectionDone>,
}

/// Живой прогресс задачи: байты, файлы и текущий файл, плюс кнопка «стоп».
#[derive(Debug, Default)]
pub struct Progress {
    cancel: CancelToken,
    bytes: AtomicU64,
    files: AtomicUsize,
    file_done: AtomicU64,
    file_total: AtomicU64,
    current_file: std::sync::Mutex<Option<String>>,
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

    pub fn file_done(&self) -> u64 {
        self.file_done.load(Ordering::SeqCst)
    }

    pub fn file_total(&self) -> u64 {
        self.file_total.load(Ordering::SeqCst)
    }

    pub fn current_file(&self) -> Option<String> {
        self.current_file
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }
}

impl Control for Progress {
    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn add_bytes(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
        self.file_done.fetch_add(bytes, Ordering::SeqCst);
    }

    fn start_file(&self, path: &std::path::Path, size: u64) {
        self.file_done.store(0, Ordering::SeqCst);
        self.file_total.store(size, Ordering::SeqCst);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        if let Ok(mut guard) = self.current_file.lock() {
            *guard = Some(name);
        }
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
    /// Политика конфликтов исходного вызова — чтобы продолжение после предупреждения о месте не теряло её.
    pub policy: ConflictPolicy,
    /// Режим проверки копии, с которым задача была поставлена: продолжения
    /// после конфликта или предупреждения о месте берут его, а не текущий сессионный.
    pub verify: tn_fs::ops::VerifyMode,
    /// Корзина или окончательное удаление — для журнала отмены.
    pub trash: bool,
    /// Сработавшая до записи проверка свободного места целевого тома.
    pub low_space: Option<LowSpace>,
    pub result: Result<OpReport, FsError>,
    /// Итог отмены: `None` у обычных операций.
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
    /// Источники со снимками выбора: нужны, чтобы продолжение после конфликта
    /// сверяло элемент, а не имя. `None` — задача поставлена без снимков.
    pub confirmed: Option<Vec<tn_fs::Confirmed>>,
    /// Итог работы с отчётом: `None`, если это была не такая задача.
    pub report: Option<Result<ReportDone, FsError>>,
    /// Идентичность запроса F4, в том числе при ошибке чтения.
    pub editor_request: Option<(u64, PathBuf)>,
    /// Содержимое F4 только в сообщении worker → UI; история хранит лишь `report`.
    pub editor_open: Option<Result<EditorReadDone, FsError>>,
    /// Итог снимка каталога: отчёт сравнения или подтверждение съёмки.
    pub dirsnapshot: Option<DirSnapshotDone>,
    /// Итог поиска одинаковых файлов: `None`, если это была не такая задача.
    pub dupes: Option<DupeDone>,
    /// Итог сравнения источника с назначением: `None`, если это была не такая задача.
    pub compare: Option<CompareDone>,
}

impl Finished {
    fn from_work(work: &Work, result: Result<OpReport, FsError>) -> Self {
        let editor_request = match work.report.as_ref() {
            Some(ReportWork::EditorOpen { request_id }) => {
                work.sources.first().map(|path| (*request_id, path.clone()))
            }
            _ => None,
        };
        let editor_report = editor_request.as_ref().map(|(_, path)| match &result {
            Ok(_) => Ok(editor_read_notice(path)),
            Err(error) => Err(error.clone()),
        });
        Self {
            id: work.id,
            kind: work.kind,
            moving: work.moving,
            sources: work.sources.clone(),
            destination: work.destination.clone(),
            policy: work.policy,
            verify: work.verify,
            trash: work.trash,
            confirmed: work.confirmed.clone(),
            low_space: None,
            result,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            thumbs: Vec::new(),
            report: editor_report,
            editor_request,
            editor_open: None,
            dupes: None,
            compare: None,
            dirsnapshot: None,
        }
    }
}

/// Итог задачи снимка: что сняли или чем кончилось сравнение.
#[derive(Clone, Debug)]
pub struct DirSnapshotDone {
    /// Имя снимка — по нему его найдут в `config::dir()/snapshots`.
    pub name: String,
    /// Каталог, который снимали или с которым сравнивали.
    pub root: PathBuf,
    /// Снятый снимок: `Some` — задача снимала. Запишется, только если `saved`.
    pub made: Option<tn_fs::dirsnapshot::DirSnapshot>,
    /// Отчёт сравнения: `Some` — задача сравнивала.
    pub diff: Option<tn_fs::dirsnapshot::DiffReport>,
    /// Снимок записан на диск.
    pub saved: bool,
    /// Не удалось записать/прочитать: причина строкой.
    pub error: Option<String>,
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
    /// Посчитано всё, что было на пути. `false` — отменили или часть дерева не читается;
    /// Число тогда видно, но выдавать его за итог нельзя.
    pub complete: bool,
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
    pub current_file: Option<String>,
    pub file_done: u64,
    pub file_total: u64,
    /// Одна строка «что и куда» для окна прогресса: источники, назначение,
    /// у удаления — корзина это или мимо неё.
    pub detail: String,
    /// Удаление идёт в корзину (`true`) или навсегда мимо неё (`false`).
    pub trash: bool,
}

/// Короткий список имён для строки описания: первые три и счётчик остатка.
fn describe_paths(paths: &[PathBuf]) -> String {
    let shown: Vec<String> = paths
        .iter()
        .take(3)
        .map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        })
        .collect();
    let mut text = shown.join(", ");
    if paths.len() > 3 {
        text.push_str(&format!(" (+{})", paths.len() - 3));
    }
    if text.is_empty() {
        text = "—".to_string();
    }
    text
}

fn describe_report(work: &ReportWork, sources: &[PathBuf]) -> String {
    match work {
        ReportWork::Compare { left, right } => {
            format!("{} ↔ {}", left.display(), right.display())
        }
        ReportWork::Verify(path) => format!("Проверка: {}", path.display()),
        ReportWork::Split { shot, part, .. } => {
            format!("{} → части по {part} байт", shot.path.display())
        }
        ReportWork::Join(shot) => match tn_fs::split::base_of_part(&shot.path) {
            Some(output) => format!("{} → {}", shot.path.display(), output.display()),
            None => shot.path.display().to_string(),
        },
        ReportWork::Snapshot {
            root,
            name,
            compare,
            ..
        } => {
            if *compare {
                format!("Сравнить {} со снимком «{name}»", root.display())
            } else {
                format!("Снимок каталога {} («{name}»)", root.display())
            }
        }
        ReportWork::CompareDirs { left, right, .. } => {
            format!("{} ↔ {}", left.display(), right.display())
        }
        ReportWork::ReadSelection { source, .. } => {
            format!("Отметки из {}", source.display())
        }
        ReportWork::TrashRestore { targets, .. } => {
            format!("Возврат из корзины: {} записей", targets.len())
        }
        ReportWork::EditorOpen { .. } => sources
            .first()
            .map(|path| format!("Открыть в правке: {}", path.display()))
            .unwrap_or_default(),
        ReportWork::WriteFile { target, .. } => {
            format!("Записать список: {}", target.display())
        }
        ReportWork::BranchSelected { roots, .. } => {
            format!("Ветка по отмеченным: {}", describe_paths(roots))
        }
    }
}

/// Строка «что и куда» для идущей задачи: считается из самой задачи в момент
/// показа, поэтому окно прогресса и `state.current_job.detail` не расходятся.
fn describe_running(work: &Work) -> String {
    if let Some(report) = &work.report {
        return describe_report(report, &work.sources);
    }
    if work.kind == "delete" {
        let names = describe_paths(&work.sources);
        return if work.trash {
            format!("В корзину: {names}")
        } else {
            format!("Навсегда, мимо корзины: {names}")
        };
    }
    if let Some(query) = &work.search {
        return format!(
            "Поиск в {}: маска «{}»{}",
            query.root.display(),
            query.mask,
            if query.subdirs {
                " · с подкаталогами"
            } else {
                ""
            }
        );
    }
    if let Some(path) = &work.measure {
        return format!("Размер каталога: {}", path.display());
    }
    if work.digest.is_some() {
        return format!("Контрольные суммы: {}", describe_paths(&work.sources));
    }
    if let Some(dupes) = &work.dupes {
        return format!("Одинаковые файлы: {}", describe_paths(&dupes.paths));
    }
    if let Some(compare) = &work.compare {
        return format!(
            "Сравнение: {} → {}",
            describe_paths(&compare.sources),
            compare.destination.display()
        );
    }
    if !work.destination.as_os_str().is_empty() {
        return format!(
            "{}: {} → {}",
            if work.moving {
                "Перемещение"
            } else {
                "Копирование"
            },
            describe_paths(&work.sources),
            work.destination.display()
        );
    }
    describe_paths(&work.sources)
}

/// Каким задачам положено окно прогресса: явно начатым пользователем операциям —
/// всем, кроме фоновых служб (миниатюры и быстрый просмотр), которые живут
/// незаметно и окном только мешали бы. Открытие правки (`editor-open`) — туда же:
/// окно правки само себе обратная связь, а карточка на быстром чтении успевала
/// только мигнуть одним кадром перед ним (жалоба человека с живой машины);
/// чтение при этом по-прежнему с контролем, и `Esc` в главном окне его прерывает.
pub fn progress_shown_for(kind: &str) -> bool {
    !matches!(kind, "thumbs" | "quick" | "editor-open")
}

impl Current {
    /// См. `progress_shown_for`.
    pub fn shows_progress(&self) -> bool {
        progress_shown_for(self.kind)
    }
}

/// Как движок исполняется. По умолчанию — настоящий `tn-fs`; тест подставляет
/// свою функцию, чтобы увидеть очередь в середине работы, а не только в конце.
pub type Runner = Box<dyn Fn(&Work) -> Result<OpReport, FsError> + Send + 'static>;

fn real_runner(work: &Work) -> Result<OpReport, FsError> {
    let control: &dyn Control = work.progress.as_ref();
    if let Some(path) = &work.measure {
        let measured = ops::measure_with(std::slice::from_ref(path), control);
        let mut report = OpReport {
            files: measured.files,
            bytes: measured.bytes,
            ..OpReport::default()
        };
        // Отменили — итога нет вовсе: отдаём отмену, а не «0 файлов» (ноль читался бы как
        // «пусто»). Нечитаемое дерево — другое дело: там число есть, но оно занижено.
        if measured.cancelled {
            return Err(FsError::Canceled);
        }
        if !measured.complete {
            report.notes.push(ops::MEASURE_INCOMPLETE_NOTE.to_string());
        }
        return Ok(report);
    }
    // Удаление — по снимкам из задачи: по выбранному пути могло оказаться другое,
    // и снимать «то, что сейчас по пути» нельзя.
    if let Some(exact) = work.exact.as_ref() {
        let mode = if work.trash {
            ops::DeleteMode::Trash
        } else {
            ops::DeleteMode::Permanent
        };
        if work.trash {
            let roots = match work.trash_roots.as_ref() {
                Some(roots) => roots.clone(),
                None => tn_fs::trashbin::Roots::from_env()?,
            };
            return tn_fs::trashbin::put_exact_in(&roots, exact, control);
        }
        return ops::remove_exact(exact, mode, control);
    }
    // Пары по сравнению (FM-107) идут мимо снимков выбора: страховка момента
    // сравнения живёт в самих парах (`PairExpect`), а не в подтверждённых снимках.
    if let Some(pairs) = work.pairs.as_ref() {
        return tn_fs::ops::copy_pairs(pairs, control, work.verify);
    }
    let seen = work.seen.as_ref();
    // Источники, подтверждённые при выборе: сверяются перед работой, расхождение — отказ
    // `element-changed`, ничего не перенесено.
    let report = if let Some(confirmed) = work.confirmed.as_ref() {
        if work.moving {
            ops::move_confirmed_seen_with(
                confirmed,
                &work.destination,
                work.policy,
                control,
                seen,
                work.verify,
            )?
        } else {
            ops::copy_confirmed_with(
                confirmed,
                &work.destination,
                work.policy,
                control,
                seen,
                work.verify,
            )?
        }
    } else if work.moving {
        ops::move_seen_with(
            &work.sources,
            &work.destination,
            work.policy,
            control,
            seen,
            work.verify,
        )?
    } else {
        ops::copy_seen_with(
            &work.sources,
            &work.destination,
            work.policy,
            control,
            seen,
            work.verify,
        )?
    };
    Ok(report)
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
    /// Строка «что и куда» для окна прогресса — снята в начале задачи.
    detail: String,
    /// Удаление идёт в корзину (`true`) или навсегда мимо неё (`false`).
    trash: bool,
}

pub struct Jobs {
    to_worker: Option<Sender<Work>>,
    from_worker: Receiver<Event>,
    queued: VecDeque<Work>,
    running: Option<Running>,
    finished: VecDeque<Finished>,
    next_id: u64,
    paused: bool,
    free_probe: Arc<std::sync::Mutex<FreeSpaceFn>>,
    /// Проверка копии после записи: сюда её ставит оболочка, отсюда она едет в задачу.
    verify: tn_fs::ops::VerifyMode,
}

impl Jobs {
    /// Очередь с настоящим движком — так её создаёт оболочка. Отказ рабочего потока на старте
    /// (ресурсы системы) — ошибка `Shell::new`, а не паника: паника в продакшене запрещена (§7).
    pub fn production() -> Result<Self, FsError> {
        Self::start(Box::new(real_runner))
    }

    /// Подменить опрос свободного места целевого каталога (для детерминированных тестов без
    /// заполнения диска).
    pub fn set_free_space_probe(&mut self, probe: FreeSpaceFn) {
        if let Ok(mut guard) = self.free_probe.lock() {
            *guard = probe;
        }
    }

    /// Включить или выключить проверку копии после записи. Действует на задачи,
    /// поставленные **после** переключения.
    pub fn set_verify(&mut self, verify: tn_fs::ops::VerifyMode) {
        self.verify = verify;
    }

    pub fn verify(&self) -> tn_fs::ops::VerifyMode {
        self.verify
    }
}

/// Рабочий поток очереди: берёт задачи по одной, пока жив отправитель.
///
/// `false` из `run_work` — «отправлять больше некому», пора выходить.
fn worker_loop(
    requests: Receiver<Work>,
    results: Sender<Event>,
    runner: Runner,
    free_probe: Arc<std::sync::Mutex<FreeSpaceFn>>,
) {
    while let Ok(work) = requests.recv() {
        let probe = free_probe
            .lock()
            .map(|guard| Arc::clone(&guard))
            .unwrap_or_else(|poison| Arc::clone(&poison.into_inner()));
        if !run_work(work, &runner, &probe, &results) {
            break;
        }
    }
}

/// Сколько байт действительно потребует передача на целевом томе: для копирования — весь объём
/// источников (`bytes`), для переноса — только те элементы, которые лежат на другом томе (перенос
/// внутри одного тома идёт через `rename` и нового места не просит).
fn transfer_needed_bytes(work: &Work, measured_bytes: u64) -> u64 {
    if work.destination.as_os_str().is_empty()
        || work.ignore_space
        || work.measure.is_some()
        || work.digest.is_some()
    {
        return 0;
    }
    if !work.moving {
        return measured_bytes;
    }
    work.sources
        .iter()
        .filter(|src| !tn_fs::drives::same_volume(src, &work.destination))
        .map(|src| tn_fs::measure(std::slice::from_ref(src)).1)
        .sum()
}

/// Одна задача целиком: оценка объёма, ветки «маленькой» работы и движок.
///
/// `false` — получатель результатов закрылся: дальше работать не для кого.
fn run_work(
    work: Work,
    runner: &Runner,
    free_probe: &FreeSpaceFn,
    results: &Sender<Event>,
) -> bool {
    // Оценка объёма — здесь же, в рабочем потоке: обход дерева
    // в потоке интерфейса был бы вводом-выводом не на своём месте (I24).
    // Счёт читает отмену: обход большого дерева — работа, которую человек
    // вправе остановить, не дожидаясь её конца.
    let progress: &dyn Control = work.progress.as_ref();
    // Пред-замер только считает итог и спрашивает отмену: его собственные
    // add_file/add_bytes в счётчик задачи не идут, иначе движок досчитает поверх
    // и прогресс убежит за сто процентов раньше времени.
    struct CancelOnly<'a>(&'a dyn Control);
    impl Control for CancelOnly<'_> {
        fn is_cancelled(&self) -> bool {
            self.0.is_cancelled()
        }
    }
    let measured = tn_fs::measure_with(&work.sources, &CancelOnly(progress));
    let bytes = measured.bytes;
    if results
        .send(Event::Measured {
            id: work.id,
            files: measured.files,
            bytes,
        })
        .is_err()
    {
        return false;
    }
    // Счёт отменили или часть дерева не прочиталась: запускать перенос по заниженному
    // объёму нельзя — «мало места» и прогресс считались бы от вранья.
    if measured.cancelled {
        return results
            .send(Event::Done(Box::new(Finished::from_work(
                &work,
                Err(FsError::Canceled),
            ))))
            .is_ok();
    }
    // Дерево не прочиталось: продолжаем, но заниженный объём назван оговоркой и не
    // Выдаётся за итог; проверка места ниже увидит меньше, чем нужно, и это
    // ложный «проходит» — потому оговорка идёт в отчёт каждой ветки.
    let incomplete = !measured.complete;
    // «Маленькие» работы: каждая сама собирает `Finished` и уходит.
    if let Some(path) = work.quick.as_ref() {
        let finished = run_quick(&work, path);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    if let Some(paths) = work.thumbs.as_ref() {
        let finished = run_thumbs(&work, paths);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    if let Some(query) = work.search.as_ref() {
        let finished = run_search(&work, query);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    if let Some(report) = work.report.as_ref() {
        let finished = run_report(&work, report);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    if let Some(dupes) = work.dupes.as_ref() {
        let finished = run_dupes(&work, dupes);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    if let Some(compare) = work.compare.clone() {
        let finished = run_compare(&work, &compare);
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    // Проверка свободного места на целевом томе — до записи первого байта.
    let needed = transfer_needed_bytes(&work, bytes);
    if needed > 0
        && let Some(available) = free_probe(&work.destination)
        && needed > available
    {
        let mut finished = Finished::from_work(&work, Ok(OpReport::default()));
        finished.low_space = Some(LowSpace { needed, available });
        return results.send(Event::Done(Box::new(finished))).is_ok();
    }
    // Суммы — отдельная работа: файлы уже известны, и передавать их движку незачем.
    let (result, digest) = run_engine(&work, runner);
    // Объём посчитан не целиком — это не ошибка операции, но и не «готово» без оговорки:
    // отчёт обязан сказать, что проверка места и прогресс считались по неполному числу.
    let result = match result {
        Ok(mut report) if incomplete => {
            report.notes.push(ops::MEASURE_INCOMPLETE_NOTE.to_string());
            Ok(report)
        }
        other => other,
    };
    let measure = match (work.measure.clone(), &result) {
        // Счёт не удался (отменили) — итога нет: строка панели останется `<dir>`,
        // А не «≥0», которое читалось бы как «пусто».
        (Some(_), Err(_)) => None,
        (None, _) => None,
        (Some(path), Ok(report)) => Some(SizeReport {
            path,
            files: report.files,
            bytes: report.bytes,
            // Оговорка «счёт неполон» из `OpReport` переезжает в `SizeReport.complete`:
            // у счёта размера нет своего отчёта, а слово «неполон» терять нельзя.
            complete: !report
                .notes
                .iter()
                .any(|note| note == ops::MEASURE_INCOMPLETE_NOTE),
        }),
    };
    let mut finished = Finished::from_work(&work, result);
    finished.measure = measure;
    finished.digest = digest;
    results.send(Event::Done(Box::new(finished))).is_ok()
}

/// Быстрый просмотр: первое чтение маленького куска файла.
fn run_quick(work: &Work, path: &std::path::Path) -> Finished {
    let view = tn_fs::quick::quick_view(path);
    let result = match &view {
        Err(error) => Err(error.clone()),
        Ok(_) => Ok(OpReport {
            files: 1,
            ..OpReport::default()
        }),
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.sources = vec![path.to_path_buf()];
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.quick = Some(view);
    finished
}

/// Эскизы: декодирование картинок — самая тяжёлая работа из «небольших»,
/// поэтому только здесь, в рабочем потоке.
fn run_thumbs(work: &Work, paths: &[(PathBuf, u64, Option<std::time::SystemTime>)]) -> Finished {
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
    let result = if cancelled {
        Err(FsError::Canceled)
    } else {
        Ok(OpReport {
            files: made.len(),
            ..OpReport::default()
        })
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.sources = paths.iter().map(|(path, _, _)| path.clone()).collect();
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.thumbs = made;
    finished
}

/// Поиск: обход дерева целиком в рабочем потоке. Отмена — тот же `Progress`,
/// что у операций: «стоп» в очереди останавливает и его.
fn run_search(work: &Work, query: &SearchQuery) -> Finished {
    let control: &dyn Control = work.progress.as_ref();
    let report = tn_fs::search::search(query, control);
    let result = if report.cancelled {
        Err(FsError::Canceled)
    } else {
        Ok(OpReport {
            files: report.hits.len(),
            ..OpReport::default()
        })
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.search = Some(report);
    finished
}

/// Поиск одинаковых файлов: чтение — здесь, отчёт и кэш возвращаются в оболочку.
fn run_dupes(work: &Work, dupes: &DupeWork) -> Finished {
    let control: &dyn Control = work.progress.as_ref();
    let mut cache = dupes.cache.clone();
    let report = tn_fs::dupes::find(&dupes.paths, control, &mut cache, dupes.confirm);
    let result = if report.canceled {
        Err(FsError::Canceled)
    } else {
        Ok(OpReport {
            files: report.groups.len(),
            ..OpReport::default()
        })
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.dupes = Some(DupeDone { report, cache });
    finished
}

/// Работа с отчётом: чтение файлов — здесь, в рабочем потоке; окно только показывает итог.
/// Отмена спрашивается там, где работа идёт по многим файлам или кускам (проверка `.sfv`,
/// разбиение, сравнение); отказ по отмене — `Canceled`, как у копии.
fn run_editor_open(work: &Work, request_id: u64) -> Finished {
    let Some(path) = work.sources.first() else {
        return Finished::from_work(
            work,
            Err(FsError::Io {
                path: None,
                message: "у F4-запроса нет пути".to_string(),
            }),
        );
    };
    // Чтение с контролем: «Остановить» в окне прогресса прерывает его по-настоящему.
    let read =
        tn_fs::read_text_file_controlled(path, super::EDIT_LIMIT, work.progress.as_ref()).map(
            |file| {
                let readonly = file.truncated
                    || tn_fs::attributes::read(path)
                        .map(|attributes| attributes.readonly)
                        .unwrap_or(false);
                EditorReadDone {
                    request_id,
                    path: path.clone(),
                    file: Arc::new(file),
                    readonly,
                }
            },
        );
    match read {
        Ok(read) => {
            let mut finished = Finished::from_work(work, Ok(OpReport::default()));
            finished.editor_open = Some(Ok(read));
            finished
        }
        Err(error) => {
            let mut finished = Finished::from_work(work, Err(error.clone()));
            finished.editor_open = Some(Err(error));
            finished
        }
    }
}

/// Сравнение источника с назначением: только чтение, итог — данные для списка,
/// а не текст отчёта. Отмена сравнения — `Err(Canceled)` в `result`, как у прочих работ.
fn run_compare(work: &Work, compare: &CompareWork) -> Finished {
    let control: &dyn Control = work.progress.as_ref();
    let mode = if compare.content {
        tn_fs::treecompare::CompareMode::Content
    } else {
        tn_fs::treecompare::CompareMode::Fast
    };
    let mut finished =
        match tn_fs::treecompare::compare_trees(&compare.sources, &compare.destination, mode, control)
        {
            Ok(report) => {
                let mut finished = Finished::from_work(work, Ok(OpReport::default()));
                finished.compare = Some(CompareDone { report });
                finished
            }
            Err(error) => Finished::from_work(work, Err(error)),
        };
    finished.moving = false;
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished
}

fn run_report(work: &Work, report: &ReportWork) -> Finished {
    if let ReportWork::EditorOpen { request_id } = report {
        return run_editor_open(work, *request_id);
    }
    let control: &dyn Control = work.progress.as_ref();
    // Снимок каталога идёт своим путём: у него не текст, а данные — отчёт
    // сравнения или снятый снимок, и запись на диск случается здесь же, в рабочем потоке.
    if let ReportWork::Snapshot {
        root,
        name,
        compare,
        verify_content,
        save,
    } = report
    {
        return run_dirsnapshot(work, root, name, *compare, *verify_content, *save, control);
    }
    let done = run_report_task(report, control);
    let result = match &done {
        Err(FsError::Canceled) => Err(FsError::Canceled),
        _ => Ok(OpReport::default()),
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.report = Some(done);
    finished
}

/// Снимок каталога: снять или сравнить, при съёмке — записать.
///
/// Всё, что трогает диск, здесь: окно получает готовые данные и ничего не считает.
#[allow(clippy::too_many_arguments)]
fn run_dirsnapshot(
    work: &Work,
    root: &Path,
    name: &str,
    compare: bool,
    verify_content: bool,
    save: bool,
    control: &dyn Control,
) -> Finished {
    let mut done = DirSnapshotDone {
        name: name.to_string(),
        root: root.to_path_buf(),
        made: None,
        diff: None,
        saved: false,
        error: None,
    };
    let path = match tn_fs::dirsnapshot::snapshot_path(name) {
        Ok(path) => path,
        Err(error) => {
            done.error = Some(error.to_string());
            let mut finished = Finished::from_work(work, Err(error));
            finished.moving = false;
            finished.destination = PathBuf::new();
            finished.trash = false;
            finished.dirsnapshot = Some(done);
            return finished;
        }
    };
    let result = if compare {
        // Читаем снимок: нет файла — это «ещё не снимали», а не «каталог не менялся».
        match tn_fs::dirsnapshot::load(&path) {
            Ok(Some(snapshot)) => {
                let report = tn_fs::dirsnapshot::compare(&snapshot, root, verify_content, control);
                let canceled = report.notes.iter().any(|note| note == "сравнение прервано");
                done.diff = Some(report);
                if canceled {
                    Err(FsError::Canceled)
                } else {
                    Ok(OpReport::default())
                }
            }
            Ok(None) => {
                done.error = Some(format!("снимка «{name}» нет: сначала снимите его"));
                Err(FsError::NotFound { path: path.clone() })
            }
            Err(error) => {
                done.error = Some(error);
                Err(FsError::Canceled)
            }
        }
    } else {
        match tn_fs::dirsnapshot::take(root, now_secs(), control) {
            Ok(snapshot) => {
                if save {
                    match tn_fs::dirsnapshot::save(&path, &snapshot) {
                        Ok(_) => done.saved = true,
                        Err(error) => {
                            done.error = Some(format!("снимок не записан: {error}"));
                        }
                    }
                }
                done.made = Some(snapshot);
                if done.error.is_some() {
                    Err(FsError::Canceled)
                } else {
                    Ok(OpReport::default())
                }
            }
            Err(error) => {
                done.error = Some(format!("{error}"));
                Err(error)
            }
        }
    };
    let mut finished = Finished::from_work(work, result);
    finished.moving = false;
    finished.destination = PathBuf::new();
    finished.trash = false;
    finished.dirsnapshot = Some(done);
    finished
}

/// Секунды от эпохи — время съёмки в отчёте и в файле снимка.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

const SELECTION_V2_HEADER: &str = "#TN-SELECTION-2\n";

fn decode_selection_file(text: &str) -> Result<Vec<PathBuf>, String> {
    if let Some(payload) = text.strip_prefix(SELECTION_V2_HEADER) {
        let paths: Vec<String> =
            serde_json::from_str(payload).map_err(|_| "selection-format-invalid".to_string())?;
        return Ok(paths.into_iter().map(PathBuf::from).collect());
    }
    // Legacy format: one path per line. Preserve leading/trailing spaces and tabs;
    // only line terminators are syntax. Newline-containing names use v2 JSON.
    Ok(text
        .split_terminator('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect())
}

fn trash_restore_canceled_before_start(targets: usize, dialog: bool) -> ReportDone {
    ReportDone {
        title: "Возврат из корзины".to_string(),
        body: format!(
            "отменено до старта; записи остались в корзине\nне начато: {targets}\nstate: canceled"
        ),
        context: Some(format!("не начато: {targets}; отменено до старта")),
        dialog,
        refresh: false,
        last_op: Some(("trash-restore", 0)),
        report: Some(OpReport {
            canceled: true,
            ..OpReport::default()
        }),
        branch: None,
        selection: None,
    }
}

fn editor_read_notice(path: &Path) -> ReportDone {
    ReportDone {
        title: "Открытие F4".to_string(),
        body: format!(
            "прочитано для F4: {}",
            safe_report_text(&path.display().to_string())
        ),
        context: None,
        dialog: false,
        refresh: false,
        last_op: None,
        report: None,
        branch: None,
        selection: None,
    }
}

fn safe_report_text(text: &str) -> String {
    text.replace('\r', "\\r").replace('\n', "\\n")
}

fn trash_restore_done(restored: tn_fs::trashcan::RestoreReport, dialog: bool) -> ReportDone {
    let mut body = Vec::new();
    for path in &restored.restored {
        body.push(format!(
            "возвращено: {}",
            safe_report_text(&path.display().to_string())
        ));
    }
    for failure in &restored.failed {
        body.push(format!(
            "не возвращено: {} — {}",
            safe_report_text(&failure.path.display().to_string()),
            safe_report_text(&failure.problem.text())
        ));
    }
    for path in &restored.left {
        body.push(format!(
            "не начато: {}",
            safe_report_text(&path.display().to_string())
        ));
    }
    if restored.canceled {
        body.push("отменено; уже возвращённые записи оставлены на месте".to_string());
    }
    if body.is_empty() {
        body.push("записей не возвращено".to_string());
    }
    let mut operation = tn_fs::ops::OpReport {
        files: restored.restored.len(),
        canceled: restored.canceled,
        ..tn_fs::ops::OpReport::default()
    };
    if let Some(failure) = restored.failed.first() {
        operation.error = Some(FsError::Io {
            path: Some(failure.path.clone()),
            message: failure.problem.text(),
        });
    }
    let state = match restored.state() {
        tn_fs::ops::OpState::Done => "done",
        tn_fs::ops::OpState::Partial => "partial",
        tn_fs::ops::OpState::Failed => "failed",
        tn_fs::ops::OpState::Canceled => "canceled",
    };
    body.push(format!("state: {state}"));
    ReportDone {
        title: "Возврат из корзины".to_string(),
        body: body.join("\n"),
        context: Some(format!(
            "возвращено: {}, ошибок: {}, не начато: {}{}",
            restored.restored.len(),
            restored.failed.len(),
            restored.left.len(),
            if restored.canceled {
                "; отменено"
            } else {
                ""
            }
        )),
        dialog,
        refresh: !restored.restored.is_empty(),
        last_op: Some(("trash-restore", restored.restored.len())),
        report: Some(operation),
        branch: None,
        selection: None,
    }
}

fn run_report_task(report: &ReportWork, control: &dyn Control) -> Result<ReportDone, FsError> {
    match report {
        ReportWork::TrashRestore { targets, dialog } => {
            let restored = tn_fs::trashcan::restore_selected(targets, control)?;
            Ok(trash_restore_done(restored, *dialog))
        }
        ReportWork::EditorOpen { .. } => Err(FsError::Io {
            path: None,
            message: "F4-read требует типизированного worker-результата".to_string(),
        }),
        ReportWork::ReadSelection {
            source,
            side,
            tab_index,
            location,
            epoch,
        } => {
            const LIMIT: u64 = 1_048_576;
            let text = tn_fs::ops::read_regular_text_bounded(source, LIMIT)?;
            let paths = decode_selection_file(&text).map_err(|message| FsError::Io {
                path: Some(source.clone()),
                message,
            })?;
            Ok(ReportDone {
                title: String::new(),
                body: String::new(),
                context: None,
                dialog: false,
                refresh: false,
                last_op: None,
                report: None,
                branch: None,
                selection: Some(SelectionDone {
                    side: *side,
                    tab_index: *tab_index,
                    location: location.clone(),
                    epoch: *epoch,
                    paths,
                }),
            })
        }
        // `run_report` routes snapshots through `run_dirsnapshot` because their result is
        // structured state, not a text-only `ReportDone`.
        ReportWork::Snapshot { .. } => unreachable!("snapshot work is handled by run_report"),
        ReportWork::Compare { left, right } => {
            let report = tn_fs::compare::compare_files_with(left, right, control)?;
            Ok(ReportDone {
                title: "Сравнить по содержимому".to_string(),
                body: report.line(&left.display().to_string(), &right.display().to_string()),
                context: None,
                dialog: true,
                refresh: false,
                last_op: None,
                report: None,
                branch: None,
                selection: None,
            })
        }
        ReportWork::Verify(list) => {
            let checked = tn_fs::digest::verify_sfv_with(list, control)?;
            let rows = &checked.rows;
            let mut body = if rows.is_empty() {
                if checked.complete() {
                    "список пуст: проверять нечего".to_string()
                } else {
                    // Ни одной строки не разобрали: это не «проверять нечего», это «список не прочитан».
                    "список не разобран: проверять нечего — ни одной строки не поняли".to_string()
                }
            } else {
                let bad = rows.iter().filter(|row| !row.ok()).count();
                let mut lines: Vec<String> = rows.iter().map(tn_fs::VerifyRow::line).collect();
                lines.push(format!("итого: {} файлов, расхождений {bad}", rows.len()));
                lines.join("\n")
            };
            // Проверка, в которой часть списка не прочитана, не называется полной.
            if let Some(note) = checked.skipped_note() {
                body.push_str(&format!(
                    "\n{note}\nпроверка неполная: эти строки не проверены"
                ));
            }
            Ok(ReportDone {
                title: "Проверить CRC-суммы".to_string(),
                body,
                context: Some(list.display().to_string()),
                dialog: true,
                refresh: false,
                last_op: None,
                report: None,
                branch: None,
                selection: None,
            })
        }
        ReportWork::Split {
            shot,
            part,
            delete_source,
        } => {
            // Ошибка не уносит сделанного: отчёт назовёт готовые части и остаток.
            let mut report = tn_fs::split::split_file_confirmed_with(shot, *part, control);
            // Исходник удаляется только после полностью успешного разрезания и
            // только если он всё ещё тот файл, что разрезали (A14).
            if *delete_source
                && report.error.is_none()
                && !report.canceled
                && !report.created.is_empty()
            {
                if shot.still_same() {
                    match std::fs::remove_file(&shot.path) {
                        Ok(()) => report.removed.push(shot.path.clone()),
                        Err(error) => {
                            report.possibly_changed.push(shot.path.clone());
                            report.error = Some(tn_fs::FsError::from_io(&error, &shot.path));
                        }
                    }
                } else {
                    report.possibly_changed.push(shot.path.clone());
                    report
                        .notes
                        .push("исходник изменился во время разрезания и не удалён".to_string());
                }
            }
            Ok(ReportDone {
                title: String::new(),
                body: String::new(),
                context: None,
                dialog: false,
                refresh: true,
                last_op: Some(("split", report.created.len())),
                report: Some(report),
                branch: None,
                selection: None,
            })
        }
        ReportWork::Join(shot) => {
            let report = tn_fs::split::join_parts_confirmed_with(shot, control);
            Ok(ReportDone {
                title: String::new(),
                body: String::new(),
                context: None,
                dialog: false,
                refresh: true,
                last_op: Some(("join", report.created.len())),
                report: Some(report),
                branch: None,
                selection: None,
            })
        }
        ReportWork::WriteFile {
            target,
            text,
            kind,
            items,
        } => {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)
                .map_err(|error| FsError::from_io(&error, target))?;
            file.write_all(text.as_bytes())
                .map_err(|error| FsError::from_io(&error, target))?;
            file.sync_all()
                .map_err(|error| FsError::from_io(&error, target))?;
            Ok(ReportDone {
                title: String::new(),
                body: String::new(),
                context: None,
                dialog: false,
                refresh: true,
                last_op: Some((*kind, *items)),
                report: None,
                branch: None,
                selection: None,
            })
        }
        ReportWork::BranchSelected {
            side,
            tab_index,
            location,
            roots,
            roots_omitted,
        } => {
            let mut entries = Vec::new();
            let mut failed = Vec::new();
            let mut failed_omitted = 0usize;
            let root_count = roots.len();
            let mut roots_processed = 0usize;
            for root in roots.iter().take(tn_fs::MAX_BRANCH_ROOTS) {
                roots_processed += 1;
                let remaining = tn_fs::MAX_BRANCH_ENTRIES.saturating_sub(entries.len());
                let scan = tn_fs::scan_branch_with_control(root, control, remaining)?;
                entries.extend(scan.entries);
                for failure in scan.failed {
                    if failed.len() < tn_fs::MAX_BRANCH_FAILURES.saturating_sub(3) {
                        failed.push(failure);
                    } else {
                        failed_omitted += 1;
                    }
                }
                if scan.truncated {
                    break;
                }
            }
            let unprocessed_roots = root_count
                .saturating_sub(roots_processed)
                .saturating_add(*roots_omitted);
            if unprocessed_roots > 0 {
                failed.push((
                    PathBuf::from("…"),
                    format!("корней не обработано: {unprocessed_roots}; результат неполон",),
                ));
            }
            if failed_omitted > 0 {
                failed.push((
                    PathBuf::from("…"),
                    format!("подробности ещё {failed_omitted} ошибок опущены",),
                ));
            }
            Ok(ReportDone {
                title: String::new(),
                body: String::new(),
                context: None,
                dialog: false,
                refresh: false,
                last_op: None,
                report: None,
                branch: Some(BranchDone {
                    side: *side,
                    tab_index: *tab_index,
                    location: location.clone(),
                    entries,
                    failed,
                }),
                selection: None,
            })
        }
        ReportWork::CompareDirs {
            left,
            right,
            recursive,
            hide_same,
        } => {
            let rows = tn_fs::compare_dirs_with(left, right, *recursive, *hide_same, control)?;
            let differs = rows.iter().filter(|row| !row.same()).count();
            let mut body: Vec<String> = rows.iter().map(tn_fs::DirDiffRow::line).collect();
            if body.is_empty() {
                body.push("совпадений нет: каталоги пусты или одинаковы".to_string());
            }
            body.push(format!(
                "итого: {} строк, расхождений {differs}",
                rows.len()
            ));
            let title = if *recursive {
                "Сравнить каталоги (с подкаталогами)"
            } else {
                "Сравнить каталоги"
            };
            Ok(ReportDone {
                title: title.to_string(),
                body: body.join("\n"),
                context: Some(format!("{} ↔ {}", left.display(), right.display())),
                dialog: true,
                refresh: false,
                last_op: None,
                report: None,
                branch: None,
                selection: None,
            })
        }
    }
}

/// Движок: контрольные суммы в своём цикле, остальное — через `runner`.
fn run_engine(work: &Work, runner: &Runner) -> (Result<OpReport, FsError>, Option<DigestReport>) {
    match work.digest.as_ref() {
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
                // Отмена спрашивается и внутри файла (по кускам): гигабайт не считается до конца
                // только потому, что «Отменить» нажали на первом мегабайте.
                match tn_fs::checksums_with(path, control) {
                    Ok(checksums) => {
                        control.add_file();
                        bytes += checksums.size;
                        report.entries.push(DigestEntry {
                            path: path.clone(),
                            checksums,
                        });
                    }
                    Err(FsError::Canceled) => {
                        canceled = true;
                        break;
                    }
                    Err(error) => report.failed.push((path.clone(), format!("{error}"))),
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
            (outcome, Some(report))
        }
        None => {
            let result = match runner(work) {
                Ok(report) => Ok(report),
                Err(error) => Err(error),
            };
            (result, None)
        }
    }
}

impl Jobs {
    /// Очередь с подставленным движком — тестам. Без потока тест не имеет смысла,
    /// поэтому отказ — падение теста (`expect` в тестах разрешён).
    #[cfg(test)]
    pub fn new(runner: Runner) -> Self {
        Self::start(runner).expect("рабочий поток очереди")
    }

    /// Очередь без потока — менеджер, который молча ничего не делает: поэтому отказ `spawn`
    /// возвращается ошибкой наверх, а не глотается.
    fn start(runner: Runner) -> Result<Self, FsError> {
        let (to_worker, requests) = channel::<Work>();
        let (results, from_worker) = channel::<Event>();
        let default_probe: FreeSpaceFn = Arc::new(|dest| {
            tn_platform::disk::free_space(&tn_fs::drives::existing_ancestor(dest))
        });
        let free_probe = Arc::new(std::sync::Mutex::new(default_probe));
        let worker_probe = Arc::clone(&free_probe);
        std::thread::Builder::new()
            .name("tn-jobs".to_string())
            .spawn(move || worker_loop(requests, results, runner, worker_probe))
            .map_err(|error| FsError::Io {
                path: None,
                message: format!("рабочий поток очереди не запущен: {error}"),
            })?;
        Ok(Self {
            to_worker: Some(to_worker),
            from_worker,
            queued: VecDeque::new(),
            running: None,
            finished: VecDeque::new(),
            next_id: 0,
            paused: false,
            free_probe,
            verify: tn_fs::ops::VerifyMode::Off,
        })
    }

    /// Удаление в очередь. `targets` — пары «путь + снимок на момент выбора»: задача помнит
    /// Элемент, а не имя (`FS-SAFETY.md` §3). `trash` — корзина (`F8`) или
    /// окончательное удаление (`Shift+Delete`).
    pub fn enqueue_delete(&mut self, targets: Vec<tn_fs::Confirmed>, trash: bool) -> u64 {
        self.enqueue_delete_in(targets, trash, None)
    }

    pub fn enqueue_delete_in(
        &mut self,
        targets: Vec<tn_fs::Confirmed>,
        trash: bool,
        trash_roots: Option<tn_fs::trashbin::Roots>,
    ) -> u64 {
        self.next_id += 1;
        let sources: Vec<PathBuf> = targets.iter().map(|target| target.path.clone()).collect();
        let work = Work {
            id: self.next_id,
            kind: "delete",
            moving: false,
            sources,
            destination: PathBuf::new(),
            policy: ConflictPolicy::Ask,
            seen: None,
            ignore_space: false,
            trash,
            trash_roots,
            exact: Some(targets),
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: None,
            verify: tn_fs::ops::VerifyMode::Off,
            pairs: None,
            compare: None,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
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
        self.enqueue_transfer(kind, moving, sources, destination, policy, false)
    }

    /// Передача с явным флагом `ignore_space` (`true`, когда человек уже подтвердил продолжение
    /// после предупреждения о месте или отвечает на конфликт имён).
    pub fn enqueue_transfer(
        &mut self,
        kind: &'static str,
        moving: bool,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        policy: ConflictPolicy,
        ignore_space: bool,
    ) -> u64 {
        self.enqueue_transfer_seen(
            kind,
            moving,
            sources,
            destination,
            policy,
            ignore_space,
            None,
            self.verify,
        )
    }

    /// То же, но с ожиданием: снимок того, что человек видел в диалоге конфликта.
    pub fn enqueue_transfer_seen(
        &mut self,
        kind: &'static str,
        moving: bool,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        policy: ConflictPolicy,
        ignore_space: bool,
        seen: Option<tn_fs::ops::Snapshot>,
        verify: tn_fs::ops::VerifyMode,
    ) -> u64 {
        self.next_id += 1;
        let work = Work {
            id: self.next_id,
            kind,
            moving,
            sources,
            destination,
            policy,
            seen,
            ignore_space,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: None,
            verify,
            pairs: None,
            compare: None,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    /// Передача по снимкам выбора: источники запоминаются такими, какими их выбрали
    /// (`tn_fs::confirm`), а не «что лежит по пути к моменту выполнения».
    pub fn enqueue_transfer_confirmed(
        &mut self,
        kind: &'static str,
        moving: bool,
        confirmed: Vec<tn_fs::Confirmed>,
        destination: PathBuf,
        policy: ConflictPolicy,
        ignore_space: bool,
    ) -> u64 {
        self.enqueue_transfer_confirmed_seen(
            kind,
            moving,
            confirmed,
            destination,
            policy,
            ignore_space,
            None,
            self.verify,
        )
    }

    /// Переносит снимки выбора вместе со снимком назначения из вопроса о конфликте.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_transfer_confirmed_seen(
        &mut self,
        kind: &'static str,
        moving: bool,
        confirmed: Vec<tn_fs::Confirmed>,
        destination: PathBuf,
        policy: ConflictPolicy,
        ignore_space: bool,
        seen: Option<tn_fs::ops::Snapshot>,
        verify: tn_fs::ops::VerifyMode,
    ) -> u64 {
        self.next_id += 1;
        let sources: Vec<PathBuf> = confirmed.iter().map(|given| given.path.clone()).collect();
        let work = Work {
            id: self.next_id,
            kind,
            moving,
            sources,
            destination,
            policy,
            seen,
            ignore_space,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: Some(confirmed),
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: None,
            verify,
            pairs: None,
            compare: None,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    /// Задача сравнения источника с назначением (FM-107). Возвращает номер задачи:
    /// по нему оболочка отличает свой итог от устаревшего.
    pub fn enqueue_compare_transfer(
        &mut self,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        content: bool,
    ) -> u64 {
        self.next_id += 1;
        let work = Work {
            id: self.next_id,
            kind: "compare-transfer",
            moving: false,
            sources: sources.clone(),
            destination: destination.clone(),
            policy: ConflictPolicy::Ask,
            seen: None,
            ignore_space: true,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: None,
            pairs: None,
            compare: Some(CompareWork {
                sources,
                destination,
                content,
            }),
            verify: tn_fs::ops::VerifyMode::Off,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    /// Копирование выбранных по сравнению пар (FM-107) — обычной очередью передачи:
    /// прогресс, журнал и итог те же, что у `copy`.
    pub fn enqueue_copy_pairs(
        &mut self,
        pairs: Vec<tn_fs::ops::CopyPair>,
        destination: PathBuf,
        verify: tn_fs::ops::VerifyMode,
    ) -> u64 {
        self.next_id += 1;
        let sources: Vec<PathBuf> = pairs.iter().map(|pair| pair.source.clone()).collect();
        let work = Work {
            id: self.next_id,
            kind: "copy",
            moving: false,
            sources,
            destination,
            policy: ConflictPolicy::Overwrite,
            seen: None,
            ignore_space: false,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: None,
            pairs: Some(pairs),
            compare: None,
            verify,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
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
            Some(path),
            None,
            None,
            None,
            None,
            None,
        )
    }

    /// Задача «посчитать суммы»: файлы уже выбраны, работа — чтение в потоке.
    /// Работа с отчётом: исходные пути — для `state.jobs`, отчёт придёт окном.
    pub fn enqueue_report(
        &mut self,
        kind: &'static str,
        sources: Vec<PathBuf>,
        report: ReportWork,
    ) -> u64 {
        self.next_id += 1;
        let work = Work {
            id: self.next_id,
            kind,
            moving: false,
            sources,
            destination: PathBuf::new(),
            policy: ConflictPolicy::Ask,
            seen: None,
            ignore_space: false,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: Some(report),
            thumbs: None,
            dupes: None,
            verify: tn_fs::ops::VerifyMode::Off,
            pairs: None,
            compare: None,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    /// Поиск одинаковых файлов: кандидаты уже выбраны панелью, чтение — в потоке.
    pub fn enqueue_dupes(
        &mut self,
        paths: Vec<PathBuf>,
        confirm: tn_fs::dupes::Confirm,
        cache: tn_fs::dupes::HashCache,
    ) -> u64 {
        self.next_id += 1;
        let work = Work {
            id: self.next_id,
            kind: "dupes",
            moving: false,
            sources: paths.clone(),
            destination: PathBuf::new(),
            policy: ConflictPolicy::Ask,
            seen: None,
            ignore_space: true,
            trash: false,
            trash_roots: None,
            exact: None,
            confirmed: None,
            measure: None,
            digest: None,
            search: None,
            quick: None,
            report: None,
            thumbs: None,
            dupes: Some(DupeWork {
                paths,
                confirm,
                cache,
            }),
            verify: tn_fs::ops::VerifyMode::Off,
            pairs: None,
            compare: None,
            progress: Arc::new(Progress::new()),
        };
        let id = work.id;
        self.queued.push_back(work);
        self.pump();
        id
    }

    pub fn enqueue_digest(&mut self, files: Vec<PathBuf>) -> u64 {
        self.enqueue_work(
            "checksums",
            false,
            files.clone(),
            PathBuf::new(),
            ConflictPolicy::Ask,
            false,
            None,
            Some(files),
            None,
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
            Some(path),
            None,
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
            Some(paths),
            None,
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
            Some(query),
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
        measure: Option<PathBuf>,
        digest: Option<Vec<PathBuf>>,
        search: Option<SearchQuery>,
        quick: Option<PathBuf>,
        thumbs: Option<Vec<(PathBuf, u64, Option<std::time::SystemTime>)>>,
        exact: Option<Vec<tn_fs::Confirmed>>,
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
            seen: None,
            ignore_space: false,
            trash,
            trash_roots: None,
            exact,
            confirmed: None,
            measure,
            digest,
            search,
            quick,
            report: None,
            thumbs,
            dupes: None,
            verify: tn_fs::ops::VerifyMode::Off,
            pairs: None,
            compare: None,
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
            self.finish(Finished::from_work(
                &work,
                Err(FsError::Io {
                    path: None,
                    message: "очередь задач недоступна".to_string(),
                }),
            ));
            return;
        }
        let detail = describe_running(&work);
        let trash = work.trash;
        self.running = Some(Running {
            id: work.id,
            kind: work.kind,
            moving: work.moving,
            progress: work.progress,
            // Итог объявит поток событием `Measured`: до него в `current` нули.
            files_total: 0,
            bytes_total: 0,
            detail,
            trash,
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
                    let mut history = (*finished).clone();
                    // Большой F4 `TextFile` нужен только до применения к модели; хранить его
                    // ещё и в журнале последних завершений удвоило бы память без пользы.
                    history.editor_open = None;
                    self.finish(history);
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
            let mut finished = Finished::from_work(
                &work,
                Ok(OpReport {
                    canceled: true,
                    ..OpReport::default()
                }),
            );
            // Поиск, снятый до старта, отвечает честно: обход не начинался.
            finished.search = work.search.as_ref().map(|query| SearchReport {
                limit: query.limit,
                cancelled: true,
                ..SearchReport::default()
            });
            if let Some(ReportWork::TrashRestore { targets, dialog }) = work.report.as_ref() {
                finished.report = Some(Ok(trash_restore_canceled_before_start(
                    targets.len(),
                    *dialog,
                )));
            }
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
            current_file: running.progress.current_file(),
            file_done: running.progress.file_done(),
            file_total: running.progress.file_total(),
            detail: running.detail.clone(),
            trash: running.trash,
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

    /// Найти завершённую задачу по ID, не смешивая её с глобальным «последним итогом».
    pub fn finished_by_id(&self, id: u64) -> Option<&Finished> {
        self.finished.iter().find(|finished| finished.id == id)
    }

    /// Забрать завершённую задачу по её ID; остальные результаты сохраняются в истории.
    pub fn take_finished(&mut self, id: u64) -> Option<Finished> {
        let index = self
            .finished
            .iter()
            .position(|finished| finished.id == id)?;
        self.finished.remove(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    #[test]
    fn running_job_describes_what_and_where_including_trash_or_not() {
        let gate = Arc::new(AtomicBool::new(false));
        let gate_for_runner = gate.clone();
        let mut queue = Jobs::new(Box::new(move |_: &Work| {
            while !gate_for_runner.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(OpReport::default())
        }));
        let dir = work_dir("describe-running");
        let source = dir.join("one.bin");
        std::fs::write(&source, b"x").expect("источник");
        queue.enqueue(
            "copy",
            false,
            vec![source.clone()],
            dir.join("out"),
            ConflictPolicy::Ask,
        );
        let start = Instant::now();
        let job = loop {
            queue.poll();
            if let Some(job) = queue.current() {
                break job;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "движок не начал работу");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(job.detail.contains("one.bin"), "{}", job.detail);
        assert!(job.detail.contains("out"), "{}", job.detail);
        assert!(!job.trash, "копирование — не удаление");
        gate.store(true, Ordering::SeqCst);
        wait_idle(&mut queue, Duration::from_secs(5));

        gate.store(false, Ordering::SeqCst);
        let confirmed = tn_fs::ops::confirm(&source).expect("снимок");
        queue.enqueue_delete_in(vec![confirmed], true, None);
        let start = Instant::now();
        let job = loop {
            queue.poll();
            if let Some(job) = queue.current() {
                break job;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "движок не начал удаление");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(job.detail.starts_with("В корзину:"), "{}", job.detail);
        assert!(job.detail.contains("one.bin"), "{}", job.detail);
        assert!(job.trash, "удаление в корзину названо флагом");
        gate.store(true, Ordering::SeqCst);
        wait_idle(&mut queue, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_window_is_for_operations_not_background_services() {
        for kind in [
            "copy", "move", "delete", "split", "join", "search", "size", "dupes", "checksums",
            "compare", "verify", "trash-restore", "snapshot-take",
        ] {
            assert!(progress_shown_for(kind), "{kind}: окно прогресса положено");
        }
        assert!(!progress_shown_for("thumbs"), "миниатюры живут фоном");
        assert!(!progress_shown_for("quick"), "быстрый просмотр — не операция");
        assert!(
            !progress_shown_for("editor-open"),
            "открытие правки — окном правки, а не мигающей карточкой"
        );
    }

    #[test]
    fn trash_restore_report_keeps_partial_cancel_details_and_real_line_breaks() {
        let done = trash_restore_done(
            tn_fs::trashcan::RestoreReport {
                restored: vec![PathBuf::from("/restored\nname.txt")],
                failed: vec![tn_fs::trashcan::RestoreFailure {
                    path: PathBuf::from("/occupied.txt"),
                    problem: tn_fs::trashcan::RestoreProblem::Occupied,
                }],
                left: vec![PathBuf::from("/left.txt")],
                canceled: true,
            },
            false,
        );

        assert!(!done.dialog, "headless consumer controls presentation");
        assert!(done.refresh, "successful partial restores refresh panels");
        assert_eq!(done.last_op, Some(("trash-restore", 1)));
        assert!(done.body.contains("возвращено: /restored\\nname.txt\n"));
        assert!(done.body.contains("не возвращено: /occupied.txt —"));
        assert!(done.body.contains("не начато: /left.txt\n"));
        assert!(
            done.body
                .contains("отменено; уже возвращённые записи оставлены на месте\nstate: partial")
        );
        assert_eq!(
            done.body.lines().count(),
            5,
            "каждый итог — отдельная строка"
        );
        assert!(done.context.as_deref().unwrap_or("").contains("отменено"));
        assert_eq!(
            done.report.as_ref().map(tn_fs::ops::OpReport::state),
            Some(tn_fs::ops::OpState::Partial)
        );
    }

    #[test]
    fn selection_file_decode_preserves_whitespace_and_v2_special_paths() {
        let legacy =
            decode_selection_file("  /tmp/leading and trailing  \r\n\t/tmp/tab\t\n").unwrap();
        assert_eq!(
            legacy,
            vec![
                PathBuf::from("  /tmp/leading and trailing  "),
                PathBuf::from("\t/tmp/tab\t")
            ]
        );
        let paths = vec!["/tmp/has\nnewline".to_string(), " /tmp/spaces ".to_string()];
        let text = format!(
            "{SELECTION_V2_HEADER}{}",
            serde_json::to_string(&paths).unwrap()
        );
        assert_eq!(
            decode_selection_file(&text).unwrap(),
            paths.into_iter().map(PathBuf::from).collect::<Vec<_>>()
        );
    }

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
            Ok(OpReport::default())
        }));

        let dir = work_dir("running");
        let source = dir.join("one.bin");
        std::fs::write(&source, vec![0u8; 4096]).expect("источник");
        let id = queue.enqueue(
            "copy",
            false,
            vec![source],
            dir.join("out"),
            ConflictPolicy::Ask,
        );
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
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "движок не начал работу"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(current.files_done, 1);
        assert_eq!(
            current.bytes_done, 1024,
            "счётчик байт двигается во время работы"
        );
        assert_eq!(
            current.bytes_total, 4096,
            "всего байт посчитал рабочий поток"
        );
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
    fn a_queued_delete_refuses_an_element_that_changed_while_it_waited() {
        // задача помнит элемент, а не имя. Пока задача ждала, по тому же пути оказался
        // другой файл — удаление встаёт, чужой файл цел (здесь — окончательное, самое опасное).
        let dir = work_dir("delete-exact");
        let path = dir.join("a.txt");
        std::fs::write(&path, b"old").expect("файл");
        let shot = tn_fs::ops::snapshot(&path).expect("снимок выбора");
        std::fs::remove_file(&path).expect("подмена");
        std::fs::write(&path, b"someone else, longer").expect("чужой файл");

        let mut queue = Jobs::production().expect("очередь");
        queue.enqueue_delete(
            vec![tn_fs::Confirmed {
                path: path.clone(),
                shot,
                tree: None,
            }],
            false,
        );
        wait_idle(&mut queue, Duration::from_secs(5));

        let finished = queue.last_finished().expect("итог");
        let error = finished.result.as_ref().expect_err("отказ, а не «удалено»");
        assert_eq!(error.code(), "element-changed", "{error:?}");
        assert!(path.exists(), "чужой файл цел");
        assert_eq!(
            std::fs::read(&path).expect("байты"),
            b"someone else, longer"
        );
    }

    #[test]
    fn a_transfer_keeps_the_verify_mode_it_was_queued_with() {
        // Режим проверки едет в задаче, а не читается из сессии при старте:
        // диалог передачи задаёт его только для этой передачи (I.7/A3).
        let dir = work_dir("verify-queued");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).expect("источник");
        std::fs::create_dir_all(&right).expect("назначение");
        let path = left.join("a.txt");
        std::fs::write(&path, b"payload").expect("файл");
        let confirmed = tn_fs::confirm(&path).expect("снимок выбора");

        let mut queue = Jobs::production().expect("очередь");
        queue.enqueue_transfer_confirmed_seen(
            "copy",
            false,
            vec![confirmed],
            right.clone(),
            ConflictPolicy::Ask,
            false,
            None,
            tn_fs::ops::VerifyMode::SizeCrc32,
        );
        wait_idle(&mut queue, Duration::from_secs(5));

        let finished = queue.last_finished().expect("итог");
        assert_eq!(
            finished.verify,
            tn_fs::ops::VerifyMode::SizeCrc32,
            "задача сохранила поставленный режим проверки"
        );
        assert_eq!(
            queue.verify(),
            tn_fs::ops::VerifyMode::Off,
            "сессионный режим не тронут"
        );
        assert!(right.join("a.txt").exists(), "копия на месте");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_queued_move_refuses_a_source_that_changed_while_it_waited() {
        // Очередь носила пути источников, а не элементы. Пока задача ждала,
        // по тому же пути оказался другой файл — и перенос унёс бы его. Здесь настоящий движок:
        // источник сверяется со снимком, снятым в момент выбора.
        let dir = work_dir("move-confirmed");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).expect("источник");
        std::fs::create_dir_all(&right).expect("назначение");
        let path = left.join("a.txt");
        std::fs::write(&path, b"the one I chose").expect("файл");
        let confirmed = tn_fs::confirm(&path).expect("снимок выбора");
        std::fs::remove_file(&path).expect("подмена");
        std::fs::write(&path, b"someone else wrote this").expect("чужой файл");

        let mut queue = Jobs::production().expect("очередь");
        queue.enqueue_transfer_confirmed(
            "move",
            true,
            vec![confirmed],
            right.clone(),
            ConflictPolicy::Ask,
            false,
        );
        wait_idle(&mut queue, Duration::from_secs(5));

        let finished = queue.last_finished().expect("итог");
        let error = finished
            .result
            .as_ref()
            .expect_err("отказ, а не перенос чужого файла");
        assert_eq!(error.code(), "element-changed", "{error:?}");
        assert_eq!(
            std::fs::read(&path).expect("чужой файл цел"),
            b"someone else wrote this"
        );
        assert!(
            !right.join("a.txt").exists(),
            "в назначении ничего не появилось"
        );
    }

    #[test]
    fn pause_keeps_the_job_waiting_and_cancel_takes_it_out_before_it_starts() {
        let mut queue = Jobs::new(Box::new(|_: &Work| Ok(OpReport::default())));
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
                assert!(
                    report.parts_left.is_empty(),
                    "не начатая задача не оставляет остатков"
                );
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
            Ok(OpReport {
                canceled: true,
                ..OpReport::default()
            })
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
        assert!(
            last.result
                .as_ref()
                .expect("отмена — не ошибка движка")
                .canceled
        );
        assert!(
            matches!(queue.cancel(999), Cancel::Unknown),
            "чужой номер честно неизвестен"
        );
    }

    #[test]
    fn two_jobs_go_one_after_another_and_ids_never_repeat() {
        let mut queue = Jobs::new(Box::new(|_: &Work| Ok(OpReport::default())));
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
