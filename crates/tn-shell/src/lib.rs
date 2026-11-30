//! Оболочка: состояние двух панелей, диспетчер команд и текстовый рендер.
//!
//! Здесь живёт всё поведение (инвариант I16): GPUI и TUI — только рендеры.
//! Модуль не знает ни про `gpui-kit`, ни про `std::fs` напрямую — только `tn-fs`.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub mod jobs;
pub mod scans;

use jobs::{Cancel, Jobs};
use scans::ScanPool;

use tn_core::command::Command;
use tn_core::entry::EntryKind;
use tn_core::dialog::{Choice, ConfirmAction, Dialog, DialogKind, MaskAction, NameAction};
use tn_core::key_settings::{KeyRow, KeySettings};
use tn_core::keys::{Chord, KeyMap};
use tn_core::menu;
use tn_core::pane::Pane;
use tn_core::sort::{SortKey, SortSpec};
use tn_fs::ops;
use tn_fs::{CancelToken, DirStamp, FsError, OpReport};

// Рендеры не зависят от `tn-fs` напрямую: политики и режимы приходят через оболочку.
pub use tn_fs::ops::{ConflictPolicy, DeleteMode, UndoPlan, UndoReport};


/// Сколько строк панели печатать в текстовом экране.
const RENDER_WINDOW: usize = 12;

/// Сколько времени кадр отдаёт разбору готовых ответов.
///
/// Каналы несут партии каталогов и итоги задач; на каталоге в 50 тыс. файлов
/// партий десятки. Разобрать всё в одном кадре — значит заморозить окно на время
/// разбора, поэтому кадр берёт по одному ответу и смотрит на часы. Остаток
/// достаётся следующему кадру, а `Tick::more` говорит, что он нужен.
pub const FRAME_BUDGET: Duration = Duration::from_millis(2);

/// Как часто смотреть на отпечаток каталога активной панели.
///
/// Чаще — лишний `stat` на кадр, реже — заметная задержка: файл, положенный извне,
/// появляется в списке не мгновенно, а через это время.
pub const WATCH_EVERY: Duration = Duration::from_millis(400);

/// Что сделал один `tick_budgeted`: сколько разобрано и осталось ли что-то.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    /// Применено партий каталога.
    pub batches: usize,
    /// Разобрано итогов задач очереди.
    pub jobs: usize,
    /// Есть ли ещё работа: следующий кадр обязателен.
    pub more: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }

    fn index(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "left" => Some(Side::Left),
            "right" => Some(Side::Right),
            _ => None,
        }
    }
}

/// Сколько ждём ответа скана, прежде чем честно сказать «не ответил».
const SCAN_TIMEOUT: Duration = Duration::from_secs(5);

/// Запрос чтения каталога: чья панель, что читаем, под каким поколением.
#[derive(Clone, Debug)]
struct PendingScan {
    side: Side,
    path: PathBuf,
    epoch: u64,
    /// Идти ли в историю: `cd` пишет, `refresh` — нет.
    record: bool,
    /// Ждёт ли кто-то итог (`cd` ждёт, обновление после операции — нет).
    waiter: bool,
    /// Меняет ли этот скан путь панели (`cd` и история — да, `refresh` — нет).
    moving: bool,
    /// Применена ли первая партия: по ней панель переезжает и получает данные,
    /// следующие партии только дополняют список.
    applied: bool,
}

/// Счётчики для `stats` и диагностики.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub scans: u64,
    pub navigations: u64,
    pub entries_seen: u64,
    pub errors: u64,
    /// Ответы сканов, отброшенные по поколению (I3): панель уже смотрит в другое место.
    pub stale: u64,
    /// Применено партий чтения: у одного каталога их столько, сколько раз он
    /// набрался по `FIRST_BATCH`/`BATCH` (двухфазная выдача).
    pub batches: u64,
}

/// Вкладки одной панели: у каждой свой путь, строки, курсор и история.
#[derive(Clone, Debug)]
pub struct TabbedPane {
    tabs: Vec<Pane>,
    active: usize,
    /// Закрытые вкладки — пути, от свежей к старой. Хранится, чтобы `Ctrl+Shift+T`
    /// возвращал каталог, а не «что-нибудь»: предел есть, история не растёт весь день.
    closed: Vec<PathBuf>,
}

/// Сколько закрытых вкладок помнить: столько же, сколько TC в «недавних».
const REOPEN_DEPTH: usize = 10;

impl TabbedPane {
    pub fn new(location: &Path) -> Self {
        Self {
            tabs: vec![Pane::new(location.to_path_buf())],
            active: 0,
            closed: Vec::new(),
        }
    }

    pub fn active(&self) -> &Pane {
        &self.tabs[self.active]
    }

    pub fn active_mut(&mut self) -> &mut Pane {
        let index = self.active;
        &mut self.tabs[index]
    }

    /// Новая вкладка открывается рядом с текущей и сразу становится активной.
    pub fn open(&mut self, location: PathBuf) {
        let index = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(index, Pane::new(location));
        self.active = index;
    }

    /// Последнюю вкладку не закрываем: панель без вкладки — это не состояние.
    pub fn close(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        self.closed.push(self.tabs[self.active].location().to_path_buf());
        while self.closed.len() > REOPEN_DEPTH {
            self.closed.remove(0);
        }
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    /// Вернуть самую свежую закрытую вкладку. `None` — закрывать было нечего.
    pub fn reopen(&mut self) -> Option<PathBuf> {
        let path = self.closed.pop()?;
        self.open(path.clone());
        Some(path)
    }

    /// Сколько закрытых вкладок помнится — для `state` и тестов.
    pub fn closed_count(&self) -> usize {
        self.closed.len()
    }

    pub fn next(&mut self) {
        self.active = (self.active + 1) % self.tabs.len();
    }

    pub fn prev(&mut self) {
        self.active = if self.active == 0 {
            self.tabs.len() - 1
        } else {
            self.active - 1
        };
    }

    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }
}

/// Операция, которая ждёт ответа на конфликт (`FS-SAFETY.md` §4).
#[derive(Clone, Debug)]
struct PendingOp {
    kind: &'static str,
    moving: bool,
    remaining: Vec<PathBuf>,
    destination: PathBuf,
}

/// Открытое меню: какой раздел и какой пункт подсвечен.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuState {
    pub section: usize,
    pub item: usize,
    /// Меню открыто на элементе под курсором (`Shift+F10`): навигация
    /// остаётся внутри разделов, у которых есть смысл в контексте файла.
    pub context: bool,
}

/// Строка панели, как её увидит вьюха: уже отформатированные размер и дата.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSnapshot {
    pub name: String,
    pub size: String,
    pub date: String,
    pub kind: EntryKind,
    pub cursor: bool,
    pub marked: bool,
    pub hidden: bool,
}

/// Панель целиком для вьюхи: путь, фильтр, строки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneSnapshot {
    pub path: String,
    pub active: bool,
    pub filter: String,
    /// Верхняя видимая строка — и колесо, и клавиши показывают одно окно.
    pub scroll: usize,
    pub rows: Vec<RowSnapshot>,
}

/// Открытая палитра: запрос набирается сюда, а не в фильтр (`INVARIANTS.md` I20).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaletteState {
    pub query: String,
}

/// Что лежит в нашем буфере обмена: пути и намерение (копировать или перенести).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// Открытый просмотр файла: то, что видно, и то, где мы стоим.
///
/// Окно не читает файл само: строки приходят из `tn_fs::read_text`, предел
/// показа и признаки (`truncated`, `binary`, `crlf`) — часть состояния, чтобы
/// вьюха могла сказать правду о том, что показано не всё.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Viewer {
    path: PathBuf,
    lines: Vec<String>,
    scroll: usize,
    bytes: u64,
    truncated: bool,
    binary: bool,
    crlf: bool,
    bom: bool,
    lossy: bool,
    /// Последний запрос поиска и строка, на которой он остановился (с единицы).
    query: String,
    hit: Option<usize>,
}

impl Viewer {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn binary(&self) -> bool {
        self.binary
    }

    pub fn crlf(&self) -> bool {
        self.crlf
    }

    pub fn bom(&self) -> bool {
        self.bom
    }

    pub fn lossy(&self) -> bool {
        self.lossy
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Номер найденной строки с единицы.
    pub fn hit(&self) -> Option<usize> {
        self.hit
    }

    /// Видимые строки: номер и текст. Окно задаётся моделью (`window_rows`),
    /// а не вьюхой, — иначе окно и текстовый экран показывали бы разное.
    pub fn rows(&self, visible: usize) -> Vec<String> {
        if self.binary {
            return vec![format!("двоичный файл: {} байт — показывать нечего", self.bytes)];
        }
        if self.lines.is_empty() {
            return vec!["файл пуст".to_string()];
        }
        let visible = visible.max(1);
        let end = (self.scroll + visible).min(self.lines.len());
        let mut out: Vec<String> = self.lines[self.scroll..end]
            .iter()
            .enumerate()
            .map(|(index, line)| format!("{:>6}  {line}", self.scroll + index + 1))
            .collect();
        if self.truncated && end == self.lines.len() {
            out.push(format!(
                "… показано начало: файл {} байт, строк {}{}",
                self.bytes,
                self.lines.len(),
                if self.lossy { ", негодный UTF-8 заменён" } else { "" }
            ));
        }
        out
    }

    /// Прокрутка с ограничением по длине файла: колесо и `PgDn` не уезжают в пустоту.
    fn scroll_by(&mut self, delta: isize, visible: usize) {
        let visible = visible.max(1);
        let last = self.lines.len().saturating_sub(visible);
        let next = (self.scroll as isize).saturating_add(delta);
        self.scroll = next.clamp(0, last as isize) as usize;
    }

    fn scroll_to(&mut self, line: usize, visible: usize) {
        let target = line.saturating_sub(1);
        self.scroll = 0;
        self.scroll_by(target as isize, visible);
    }
}

/// Короткий отчёт об операции для `state` и протокола.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastOp {
    pub kind: &'static str,
    pub report: OpReport,
}

/// Что произошло от команды. `NotImplemented` — честный ответ для команд,
/// которые зарегистрированы, но появятся позже: молча «ничего не произошло» хуже.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Quit,
    /// Работа принята в очередь: номер задачи виден в `state.jobs` и `status`.
    Queued(u64),
    /// Открыт диалог: работа ждёт ответа, а не завершилась.
    Question(String),
    NotImplemented(Command),
    Error(String),
}

pub struct Shell {
    left: TabbedPane,
    right: TabbedPane,
    active: Side,
    map: KeyMap,
    stats: Stats,
    quit: bool,
    /// Итог последней операции: агент читает его в `state`, человек — в статусе.
    last_op: Option<LastOp>,
    clipboard: Option<Clipboard>,
    menu: Option<MenuState>,
    palette: Option<PaletteState>,
    dialog: Option<Dialog>,
    /// Экран настройки клавиш (`KEYS.md` §8): открыт — значит клавиши идут ему.
    keys: Option<KeySettings>,
    pending_op: Option<PendingOp>,
    /// Очередь задач: операции идут в своём потоке (M6, I12).
    jobs: Jobs,
    /// Чтение каталогов идёт вне потока интерфейса (I24), поколения — на панель (I3).
    scans: ScanPool,
    scan_epoch: [u64; 2],
    /// Запросы, ответ на которые ещё не пришёл: чей, куда и под каким поколением.
    pending_scans: Vec<PendingScan>,
    /// Готовые ответы, которые ждёт синхронный вызов `load`: (поколение, итог).
    finished_scans: Vec<(u64, Result<(), FsError>)>,
    /// Где лежат привязки клавиш. Путь известен всегда, файл может не существовать:
    /// тогда действуют умолчания.
    keys_path: PathBuf,
    /// Что случилось при последнем сохранении настроек: молчаливая потеря прав
    /// на файл выглядела бы как «клавиши сами сбросились».
    keys_note: Option<String>,
    /// Итог последней законченной задачи. Хранится отдельно от возврата `drain_jobs`,
    /// потому что очередь подтягивает и отрисовка: без этого `status` между `copy`
    /// и `wait` съедал бы ответ на операцию.
    last_job: Option<Outcome>,
    /// Журнал отмены: что можно вернуть назад, от свежего к старому.
    ///
    /// Хранится **в памяти сессии** и только по отчётам операций: отмена обещает
    /// ровно то, что операция записала в отчёте (`docs/UNDO.md`). Предел глубины —
    /// десять шагов: журнал не должен расти вместе с рабочим днём.
    undo_log: Vec<UndoPlan>,
    /// Открытый просмотр (`F3`) и `Enter` на файле: пока он открыт, стрелки
    /// листают файл, а не список (`INVARIANTS.md` I20).
    viewer: Option<Viewer>,
    /// Начало прерванной конфликтом операции: её отчёт ещё не полон, но план
    /// отмены уже копится, чтобы отмена не потеряла первую половину.
    pending_undo: Option<UndoPlan>,
    /// Операция, которую отменить нельзя, и причина — чтобы `Ctrl+Z` не молчал.
    undo_gap: Option<String>,
    /// Сколько строк панели видно на экране. Это свойство **окна**, а не
    /// модели: текстовый протокол показывает 12 строк (`RENDER_WINDOW`), живое
    /// окно — столько, сколько влезло. Все решения о прокрутке (колесо, `PgUp`,
    /// «курсор виден») принимаются по этому числу, иначе курсор уезжал бы за
    /// нижний край высокого окна: панель держала бы его в окне из 12 строк.
    window_rows: usize,
    /// Посчитанные размеры каталогов: `space` на каталоге кладёт сюда сумму.
    /// Живёт до перечитывания каталога — размер мог измениться.
    measured: HashMap<PathBuf, u64>,
    /// Что сейчас считается: пока задача идёт, статус говорит об этом словами.
    measuring: Option<PathBuf>,
    /// Вид, запомненный по папке (доктрина `ARCHITECTURE.md` §4a): только отличия
    /// от умолчания, чтобы папка продолжала следовать за изменением умолчания.
    views: HashMap<PathBuf, SortSpec>,
    /// Отпечаток каталога активной панели: по нему видно, что кто-то другой положил
    /// файл рядом (M7). Сравнивается не чаще, чем раз в `WATCH_EVERY`.
    ///
    /// Смотрит на диск только графика: у протокола каждый `screen` обязан быть
    /// повторяемым, а фоновая перезагрузка списка ломала бы скрипты.
    watch: Option<DirStamp>,
    last_watch: Instant,
}

impl Shell {
    pub fn new_at(left: &Path, right: &Path) -> Result<Self, FsError> {
        Self::with_scans(left, right, ScanPool::default())
    }

    /// То же, но с явным путём настроек: так тест не трогает настоящий конфиг.
    pub fn new_at_with_keys(
        left: &Path,
        right: &Path,
        keys_path: PathBuf,
    ) -> Result<Self, FsError> {
        let mut shell = Self::with_scans(left, right, ScanPool::default())?;
        shell.keys_path = keys_path;
        shell.load_keys();
        Ok(shell)
    }

    /// Та же оболочка, но с подставленным чтением каталогов: тест так проверяет
    /// поколения, не полагаясь на скорость диска.
    fn with_scans(left: &Path, right: &Path, scans: ScanPool) -> Result<Self, FsError> {
        let mut shell = Self {
            left: TabbedPane::new(left),
            right: TabbedPane::new(right),
            active: Side::Left,
            map: KeyMap::default_map(),
            stats: Stats::default(),
            quit: false,
            last_op: None,
            clipboard: None,
            menu: None,
            palette: None,
            dialog: None,
            keys: None,
            pending_op: None,
            jobs: Jobs::default(),
            scans,
            scan_epoch: [0, 0],
            pending_scans: Vec::new(),
            finished_scans: Vec::new(),
            keys_path: tn_fs::config::keys_path(),
            keys_note: None,
            last_job: None,
            views: HashMap::new(),
            undo_log: Vec::new(),
            pending_undo: None,
            undo_gap: None,
            viewer: None,
            window_rows: RENDER_WINDOW,
            measured: HashMap::new(),
            measuring: None,
            watch: None,
            last_watch: Instant::now(),
        };
        shell.load(Side::Left, left, false)?;
        shell.load(Side::Right, right, false)?;
        shell.load_keys();
        Ok(shell)
    }

    pub fn new(start: &Path) -> Result<Self, FsError> {
        Self::new_at(start, start)
    }

    /// Прочитать каталог и показать его на панели.
    ///
    /// Сам `read_dir` делает поток чтения (`scans`), а не поток интерфейса (I24).
    /// Этот вызов только ждёт ответ: команде `cd` нужен итог — ошибка «нет такого
    /// каталога» обязана прозвучать здесь, а не когда-нибудь потом.
    fn load(&mut self, side: Side, path: &Path, record: bool) -> Result<(), FsError> {
        let epoch = self.request_scan(side, path, record, true);
        let start = Instant::now();
        loop {
            self.apply_scans();
            if let Some(index) = self
                .finished_scans
                .iter()
                .position(|(answered, _)| *answered == epoch)
            {
                let (_, result) = self.finished_scans.remove(index);
                return result;
            }
            if start.elapsed() >= SCAN_TIMEOUT {
                return Err(FsError::Io {
                    path: Some(path.to_path_buf()),
                    message: "скан не ответил".to_string(),
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Попросить прочитать каталог под новым поколением панели. Ответ придёт
    /// в `apply_scans`; никто не обязан его ждать — обновление панелей после
    /// операции как раз этого не делает.
    fn request_scan(&mut self, side: Side, path: &Path, record: bool, waiter: bool) -> u64 {
        let epoch = self.scan_epoch[side.index()] + 1;
        self.scan_epoch[side.index()] = epoch;
        self.pending_scans.push(PendingScan {
            side,
            path: path.to_path_buf(),
            epoch,
            record,
            waiter,
            // Переезд виден по пути: панель уедет только когда ответ применится,
            // поэтому «тот же каталог» проверять нечего — проверять надо только
            // перечитывание, где панель уже стоит на месте.
            moving: self.pane(side).location() != path,
            applied: false,
        });
        self.scans.request(path.to_path_buf(), epoch);
        epoch
    }

    /// Забрать готовые сканы.
    ///
    /// Ответ применяется, только если поколение то же, под которым его просили, и
    /// (для перечитывания) панель всё ещё в том же каталоге (I3). Партии одного
    /// чтения применяются по мере прихода: первая сразу делает панель живой,
    /// следующие дополняют список, а не заменяют его.
    pub fn apply_scans(&mut self) {
        while let Some(answer) = self.scans.poll_one() {
            self.apply_answer(answer);
        }
    }

    /// Применить один ответ чтения. Отдельная функция, потому что «партия или
    /// конец», «первая ли это партия» и «кто ждёт» — правила, которые надо
    /// проверять тестом без диска и без гонок.
    fn apply_answer(&mut self, answer: scans::Answer) {
        let Some(index) = self.pending_scans.iter().position(|pending| {
            pending.epoch == answer.epoch && pending.path == answer.path
        }) else {
            // Запрос из прошлой жизни: ответ никому не нужен.
            return;
        };
        let side = self.pending_scans[index].side;
        let epoch = self.pending_scans[index].epoch;
        let record = self.pending_scans[index].record;
        let waiter = self.pending_scans[index].waiter;
        let moving = self.pending_scans[index].moving;
        let applied = self.pending_scans[index].applied;
        let current = self.scan_epoch[side.index()];
        // Переход применяет новый путь сам, поэтому «тот же каталог» требуется
        // только от перечитывания: там панель уже стоит на месте.
        let same_place = self.pane(side).location() == answer.path;
        let fresh = scans::accepts(epoch, current) && (moving || same_place);
        if !fresh {
            self.stats.stale += 1;
        }

        match answer.result {
            Ok(batch) => {
                // Ожидающий получает ответ на первой же партии: ошибку «нет
                // такого каталога» уже нельзя получить, а ждать конца каталога
                // в 50 тыс. файлов незачем — панель уже можно показывать.
                if waiter && !applied {
                    self.finished_scans.push((epoch, Ok(())));
                    self.pending_scans[index].applied = true;
                }
                if fresh {
                    self.stats.entries_seen += batch.entries.len() as u64;
                    self.stats.batches += 1;
                    let spec = self.views.get(&answer.path).copied().unwrap_or_default();
                    let pane = self.pane_mut(side);
                    if !applied {
                        if record {
                            pane.navigate_to(answer.path.clone());
                        } else {
                            pane.reset_location(answer.path.clone());
                        }
                        pane.set_sort(spec);
                        pane.set_entries(batch.entries);
                        self.pending_scans[index].applied = true;
                    } else {
                        pane.append_entries(batch.entries);
                    }
                }
                if batch.last {
                    if fresh {
                        self.stats.scans += 1;
                    }
                    self.pending_scans.remove(index);
                }
            }
            Err(error) => {
                if waiter && !applied {
                    self.finished_scans.push((epoch, Err(error)));
                } else {
                    self.stats.errors += 1;
                }
                self.pending_scans.remove(index);
            }
        }
    }

    /// Дождаться, пока все запрошенные сканы ответят. Так `screen`, `state` и
    /// `status` показывают то же, что показали бы при синхронном чтении, но
    /// файловые вызовы делает поток чтения.
    pub fn settle_scans(&mut self) {
        let start = Instant::now();
        loop {
            self.apply_scans();
            if self.pending_scans.is_empty() {
                return;
            }
            if start.elapsed() >= SCAN_TIMEOUT {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Запомнить вид текущей папки перед уходом: сортировка, равная умолчанию, не хранится.
    fn remember_view(&mut self, side: Side) {
        let pane = self.pane(side);
        let path = pane.location().to_path_buf();
        let spec = pane.sort();
        if spec == SortSpec::default() {
            self.views.remove(&path);
        } else {
            self.views.insert(path, spec);
        }
    }

    pub fn pane(&self, side: Side) -> &Pane {
        self.tabs(side).active()
    }

    pub fn pane_mut(&mut self, side: Side) -> &mut Pane {
        self.tabs_mut(side).active_mut()
    }

    pub fn tabs(&self, side: Side) -> &TabbedPane {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn tabs_mut(&mut self, side: Side) -> &mut TabbedPane {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub fn active(&self) -> Side {
        self.active
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub fn has_quit(&self) -> bool {
        self.quit
    }

    pub fn navigate(&mut self, side: Side, path: &Path) -> Outcome {
        self.remember_view(side);
        match self.load(side, path, true) {
            Ok(()) => {
                self.stats.navigations += 1;
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    /// Нажатие клавиши по строке привязки: `f5`, `ctrl-f3`, `num+`.
    ///
    /// Открытые меню и палитра забирают клавиши первыми (`INVARIANTS.md` I20):
    /// стрелка в открытом меню двигает пункт, а не курсор в панели.
    pub fn press(&mut self, text: &str) -> Outcome {
        if self.dialog.is_some()
            && let Some(outcome) = self.press_in_dialog(text)
        {
            return outcome;
        }
        if self.keys.is_some()
            && let Some(outcome) = self.press_in_keys(text)
        {
            return outcome;
        }
        if self.menu.is_some()
            && let Some(outcome) = self.press_in_menu(text)
        {
            return outcome;
        }
        if self.palette.is_some()
            && let Some(outcome) = self.press_in_palette(text)
        {
            return outcome;
        }
        // Просмотр — верхний слой после диалогов и меню: `Esc` закрывает его,
        // а не снимает фильтр панели под ним (I20, порядок `Esc`).
        if self.viewer.is_some() && matches!(text, "escape" | "esc") {
            return self.viewer_close();
        }
        self.press_global(text)
    }

    fn press_in_dialog(&mut self, text: &str) -> Option<Outcome> {
        let has_input = self.dialog.as_ref().map(Dialog::has_input).unwrap_or(false);
        match text {
            "escape" => Some(self.dialog_cancel()),
            "enter" => Some(self.dialog_accept()),
            "tab" | "down" if !has_input => Some(self.dialog_move_choice(1)),
            "up" if !has_input => Some(self.dialog_move_choice(-1)),
            "backspace" if has_input => Some(self.dialog_backspace()),
            // В поле стрелки двигают каретку, а не курсор в панели: открытый диалог
            // забирает ввод целиком (I20).
            "left" if has_input => Some(self.dialog_move_caret(true)),
            "right" if has_input => Some(self.dialog_move_caret(false)),
            // В поле `Ctrl+A` — это «выделить всё», а не «отметить всё» в панели.
            "ctrl-a" | "ctrl-shift-a" if has_input => Some(self.dialog_select_all()),
            other => {
                let chord = Chord::parse(other)?;
                match chord.key {
                    tn_core::keys::Key::Char(ch)
                        if has_input && (ch.is_alphanumeric() || " ._-*?;".contains(ch)) =>
                    {
                        Some(self.dialog_type(&ch.to_string()))
                    }
                    _ => None,
                }
            }
        }
    }

    /// Клавиши в экране настроек: стрелки листают список, `Enter` ждёт новую
    /// клавишу, `Delete` возвращает дефолт. В режиме ожидания первое же нажатие
    /// становится привязкой — включая `F5`, поэтому экран и забирает ввод целиком.
    fn press_in_keys(&mut self, text: &str) -> Option<Outcome> {
        let capturing = self.keys.as_ref().map(|screen| screen.capturing).unwrap_or(false);
        if capturing {
            return Some(match text {
                "escape" => self.keys_cancel_capture(),
                _ => self.keys_bind(text),
            });
        }
        match text {
            "up" => Some(self.keys_move(-1)),
            "down" => Some(self.keys_move(1)),
            "enter" => Some(self.keys_capture()),
            "delete" => Some(self.keys_reset()),
            "escape" | "f10" => Some(self.keys_close()),
            _ => None,
        }
    }

    fn press_in_menu(&mut self, text: &str) -> Option<Outcome> {
        match text {
            "up" => Some(self.menu_move(-1)),
            "down" => Some(self.menu_move(1)),
            "left" => Some(self.menu_section(-1)),
            "right" => Some(self.menu_section(1)),
            "enter" => Some(self.menu_run()),
            "escape" | "f10" => Some(self.menu_close()),
            _ => None,
        }
    }

    fn press_in_palette(&mut self, text: &str) -> Option<Outcome> {
        let outcome = match text {
            "escape" => {
                self.palette = None;
                Outcome::Done
            }
            "enter" => return Some(self.palette_run()),
            "backspace" => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.query.pop();
                }
                Outcome::Done
            }
            other => match Chord::parse(other).map(|chord| chord.key) {
                Some(tn_core::keys::Key::Char(ch)) if ch.is_alphanumeric() || ch == ' ' => {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.query.push(ch.to_lowercase().next().unwrap_or(ch));
                    }
                    Outcome::Done
                }
                _ => return None,
            },
        };
        Some(outcome)
    }

    fn press_global(&mut self, text: &str) -> Outcome {
        let Some(chord) = Chord::parse(text) else {
            self.stats.errors += 1;
            return Outcome::Error(format!("unknown-key: {text}"));
        };
        match self.map.command_for(&chord) {
            Some(command) => self.dispatch(command),
            None => {
                self.stats.errors += 1;
                Outcome::Error(format!("unbound: {}", chord.label()))
            }
        }
    }

    /// Любая команда проходит здесь: после неё окно прокрутки обеих панелей
    /// приведено в порядок. Иначе `state` показывал бы окно, из которого курсор
    /// уже уехал, и агент читал бы два разных ответа про одну панель.
    pub fn dispatch(&mut self, command: Command) -> Outcome {
        // Очередь двигается до команды: ответ на `status` обязан видеть уже
        // законченную работу, а не ту, что была закончена до неё.
        let _ = self.drain_jobs();
        let outcome = self.dispatch_command(command);
        let rows = self.window_rows;
        for side in [Side::Left, Side::Right] {
            self.pane_mut(side).ensure_visible(rows);
        }
        outcome
    }

    fn dispatch_command(&mut self, command: Command) -> Outcome {
        let side = self.active;
        // Открытый просмотр забирает навигацию: стрелки и страницы листают файл,
        // а курсор панели стоит там, где его оставили (I20).
        if self.viewer.is_some() {
            let page = self.viewer_rows_count() as isize;
            match command {
                Command::CursorUp => return self.viewer_scroll(-1),
                Command::CursorDown => return self.viewer_scroll(1),
                Command::PageUp => return self.viewer_scroll(-page),
                Command::PageDown => return self.viewer_scroll(page),
                Command::CursorFirst => return self.viewer_scroll(isize::MIN / 4),
                Command::CursorLast => return self.viewer_scroll(isize::MAX / 4),
                _ => {}
            }
        }
        match command {
            Command::CursorUp => {
                self.pane_mut(side).move_cursor(-1);
                Outcome::Done
            }
            Command::CursorDown => {
                self.pane_mut(side).move_cursor(1);
                Outcome::Done
            }
            Command::PageUp => {
                let page = self.window_rows as isize;
                self.pane_mut(side).move_cursor(-page);
                Outcome::Done
            }
            Command::PageDown => {
                let page = self.window_rows as isize;
                self.pane_mut(side).move_cursor(page);
                Outcome::Done
            }
            Command::CursorFirst => {
                self.pane_mut(side).set_cursor(0);
                Outcome::Done
            }
            Command::CursorLast => {
                let last = self.pane(side).rows().len().saturating_sub(1);
                self.pane_mut(side).set_cursor(last);
                Outcome::Done
            }
            // В режиме списка горизонтальные стрелки курсор не двигают.
            Command::CursorLeft | Command::CursorRight => Outcome::Done,
            Command::Activate => {
                let Some(entry) = self.pane(side).cursor_entry().cloned() else {
                    return Outcome::Done;
                };
                match entry.kind() {
                    EntryKind::Parent => match parent_of(self.pane(side).location()) {
                        Some(parent) => self.navigate(side, &parent),
                        None => Outcome::Done,
                    },
                    EntryKind::Dir => self.navigate(side, entry.path()),
                    // `Enter` на файле — это `F3`, как в TC: просмотр, а не тишина.
                    EntryKind::File => self.open_view(),
                }
            }
            Command::Leave => match parent_of(self.pane(side).location()) {
                Some(parent) => self.navigate(side, &parent),
                None => Outcome::Done,
            },
            Command::HistoryBack | Command::HistoryForward => {
                self.remember_view(side);
                let target = if command == Command::HistoryBack {
                    self.pane_mut(side).history_back()
                } else {
                    self.pane_mut(side).history_forward()
                };
                match target {
                    Some(path) => match self.load(side, &path, false) {
                        Ok(()) => {
                            self.stats.navigations += 1;
                            Outcome::Done
                        }
                        Err(error) => {
                            self.stats.errors += 1;
                            Outcome::Error(format!("{}: {error}", error.code()))
                        }
                    },
                    None => Outcome::Done,
                }
            }
            Command::NewTab => {
                let path = self.pane(side).location().to_path_buf();
                self.tabs_mut(side).open(path.clone());
                match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
                }
            }
            Command::CloseTab => {
                if self.tabs_mut(side).close() {
                    Outcome::Done
                } else {
                    Outcome::Error("last-tab".to_string())
                }
            }
            Command::ReopenTab => match self.tabs_mut(side).reopen() {
                // Возвращённая вкладка читается так же, как новая: путь мог исчезнуть,
                // пока вкладка была закрыта, и об этом надо сказать.
                Some(path) => match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
                },
                None => Outcome::Error("no-closed-tab".to_string()),
            },
            Command::NextTab => {
                self.tabs_mut(side).next();
                Outcome::Done
            }
            Command::PrevTab => {
                self.tabs_mut(side).prev();
                Outcome::Done
            }
            Command::Refresh => {
                // Перечитывание не пишет в историю: путь тот же.
                let path = self.pane(side).location().to_path_buf();
                match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => {
                        self.stats.errors += 1;
                        Outcome::Error(format!("{}: {error}", error.code()))
                    }
                }
            }
            Command::SwitchPane => {
                self.active = side.other();
                Outcome::Done
            }
            Command::SwapPanes => {
                std::mem::swap(&mut self.left, &mut self.right);
                Outcome::Done
            }
            Command::GoToOtherPane => {
                let target = self.pane(side.other()).location().to_path_buf();
                self.navigate(side, &target)
            }
            Command::GoToRoot => {
                let root = self
                    .pane(side)
                    .location()
                    .ancestors()
                    .last()
                    .map(Path::to_path_buf);
                match root {
                    Some(root) => self.navigate(side, &root),
                    None => Outcome::Done,
                }
            }
            Command::CloseAllTabs => {
                // Все, кроме активной: панель без вкладки — не состояние.
                let keep = self.pane(side).location().to_path_buf();
                *self.tabs_mut(side) = TabbedPane::new(&keep);
                match self.load(side, &keep, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
                }
            }
            Command::ToggleHidden => {
                let show = !self.pane(side).show_hidden();
                self.pane_mut(side).set_show_hidden(show);
                Outcome::Done
            }
            Command::SortByName => self.sort(side, SortKey::Name),
            Command::SortByType => self.sort(side, SortKey::Extension),
            Command::SortByModified => self.sort(side, SortKey::Modified),
            Command::SortBySize => self.sort(side, SortKey::Size),
            Command::SortUnsorted => self.sort(side, SortKey::Unsorted),
            Command::ToggleMark => {
                self.pane_mut(side).toggle_mark_at_cursor();
                self.advance_after_mark(side);
                Outcome::Done
            }
            Command::MarkAll => {
                self.pane_mut(side).mark_all();
                Outcome::Done
            }
            Command::ClearMarks => {
                self.pane_mut(side).clear_marks();
                Outcome::Done
            }
            Command::InvertMarks => {
                self.pane_mut(side).invert_marks();
                Outcome::Done
            }
            Command::MarkSameExtension => {
                self.pane_mut(side).mark_same_extension_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameExtension => {
                self.pane_mut(side).unmark_same_extension_as_cursor();
                Outcome::Done
            }
            Command::MenuOpen => self.menu_open(),
            Command::ContextMenu => self.menu_open_context(),
            Command::KeySettings => self.keys_open(),
            Command::CleanParts => self.clean_parts(),
            Command::MenuClose => self.menu_close(),
            Command::CommandPalette => self.palette_open(),
            Command::ClipboardCopy => self.clipboard_set(false),
            Command::ClipboardCut => self.clipboard_set(true),
            Command::Paste => self.paste(ConflictPolicy::Ask),
            Command::CreateDir => self.dialog_open(Dialog::name(NameAction::CreateDir, "")),
            Command::CreateFile => self.dialog_open(Dialog::name(NameAction::CreateFile, "")),
            Command::Rename => {
                let initial = self
                    .pane(side)
                    .cursor_entry()
                    .filter(|entry| entry.kind() != EntryKind::Parent)
                    .map(|entry| entry.display().to_string())
                    .unwrap_or_default();
                if initial.is_empty() {
                    Outcome::Error("nothing-selected".to_string())
                } else {
                    self.dialog_open(Dialog::name(NameAction::Rename, &initial))
                }
            }
            Command::Delete => {
                let count = self.selection(side).len();
                if count == 0 {
                    Outcome::Error("nothing-selected".to_string())
                } else {
                    self.dialog_open(Dialog::confirm(ConfirmAction::TrashDelete, count))
                }
            }
            Command::DeletePermanent => {
                let count = self.selection(side).len();
                if count == 0 {
                    Outcome::Error("nothing-selected".to_string())
                } else {
                    self.dialog_open(Dialog::confirm(ConfirmAction::PermanentDelete, count))
                }
            }
            Command::View => self.open_view(),
            Command::Undo => self.undo(),
            Command::DirSize => self.dir_size(),
            Command::MarkUpExtend => self.mark_extend(-1),
            Command::MarkDownExtend => self.mark_extend(1),
            Command::MarkMask => self.dialog_open(Dialog::mask(MaskAction::Mark)),
            Command::UnmarkMask => self.dialog_open(Dialog::mask(MaskAction::Unmark)),
            Command::Copy => self.copy_selection(ConflictPolicy::Ask),
            Command::Move => self.move_selection(ConflictPolicy::Ask),
            Command::ClearFilter => {
                self.pane_mut(side).set_filter(String::new());
                Outcome::Done
            }
            // Быстрый фильтр — диалог, а не отдельный режим ввода: тогда приоритет
            // ввода и порядок `Esc` одни для всего (`INVARIANTS.md` I20).
            Command::FocusFilter => {
                let initial = self.pane(side).filter().to_string();
                self.dialog_open(Dialog::filter(&initial))
            }
            Command::Quit => {
                self.quit = true;
                Outcome::Quit
            }
            other => Outcome::NotImplemented(other),
        }
    }

    /// После `Insert` курсор уходит на строку ниже, как в TC: иначе отметку не видно.
    fn advance_after_mark(&mut self, side: Side) {
        self.pane_mut(side).move_cursor(1);
    }

    /// `Shift+↑/↓`: отметить диапазон от прошлой отметки до новой строки.
    fn mark_extend(&mut self, delta: isize) -> Outcome {
        let side = self.active;
        let added = self.pane_mut(side).extend_marks(delta);
        let pane = self.pane(side);
        if pane.marked_count() == 0 {
            Outcome::Error("nothing-marked".to_string())
        } else if added == 0 {
            // Диапазон уже был отмечен целиком: это не ошибка, но и не новость.
            Outcome::Done
        } else {
            Outcome::Done
        }
    }

    /// `space`: сколько весит каталог под курсором.
    ///
    /// Считает поток задач (`I24`), а не интерфейс: обход большого дерева — это
    /// секунды. У файла размер уже известен, спрашивать нечего.
    pub fn dir_size(&mut self) -> Outcome {
        let side = self.active;
        let Some(entry) = self.pane(side).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == tn_core::entry::EntryKind::Parent {
            return Outcome::Error("nothing-selected".to_string());
        }
        let path = entry.path().to_path_buf();
        if !entry.is_dir() {
            self.measured.insert(path, entry.size());
            return Outcome::Done;
        }
        self.measuring = Some(path.clone());
        let id = self.jobs.enqueue_measure(path);
        Outcome::Queued(id)
    }

    /// Сколько строк панели помещается в окне. Фронтенд сообщает это числом
    /// перед отрисовкой: модель не имеет права угадывать высоту окна.
    pub fn set_window_rows(&mut self, rows: usize) {
        let rows = rows.clamp(1, 500);
        if rows == self.window_rows {
            return;
        }
        self.window_rows = rows;
        for side in [Side::Left, Side::Right] {
            self.pane_mut(side).ensure_visible(rows);
        }
    }

    /// Сколько строк модель считает видимыми — для строки состояния и тестов.
    pub fn window_rows(&self) -> usize {
        self.window_rows
    }

    /// Сколько весит каталог, если это уже посчитано.
    pub fn measured_size(&self, path: &Path) -> Option<u64> {
        self.measured.get(path).copied()
    }

    /// Идёт ли сейчас счёт размера — для строки состояния.
    pub fn measuring(&self) -> Option<&Path> {
        self.measuring.as_deref()
    }

    /// Короткая сводка для строки состояния окна: что отмечено, что можно
    /// отменить, что считается. Текст живёт здесь, а не во вьюхе, — иначе окно и
    /// протокол начнут считать по-своему (I16).
    pub fn hint_line(&self) -> String {
        let pane = self.pane(self.active);
        let mut parts: Vec<String> = Vec::new();
        if pane.marked_count() > 0 {
            parts.push(format!(
                "отмечено {} ({})",
                pane.marked_count(),
                human_size(pane.marked_bytes())
            ));
        }
        if let Some((kind, items, complete)) = self.undo_next() {
            parts.push(format!(
                "отменить: {kind} ({items}{})",
                if complete { "" } else { ", не целиком" }
            ));
        }
        if self.measuring.is_some() {
            parts.push("считаю размер".to_string());
        }
        parts.join(" · ")
    }

    pub fn mark_mask(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        let count = self.pane_mut(side).mark_mask(mask);
        if count == 0 {
            Outcome::Error("no-match".to_string())
        } else {
            Outcome::Done
        }
    }

    pub fn unmark_mask(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        // Снятие по маске, которая никого не нашла, — это не «сделано»: человек
        // иначе не поймёт, почему отметки на месте (в отличие от «уже снято»).
        let count = self.pane_mut(side).unmark_mask(mask);
        if count == 0 {
            Outcome::Error("no-match".to_string())
        } else {
            Outcome::Done
        }
    }

    /// Отметка строки по номеру с экрана (1-based) — для протокола.
    pub fn mark_row(&mut self, row: usize, marked: bool) -> Outcome {
        let side = self.active;
        let last = self.pane(side).rows().len().saturating_sub(1);
        let index = row.saturating_sub(1).min(last);
        let path = self.pane(side).rows().get(index).map(|entry| entry.path().to_path_buf());
        match path {
            Some(path) => {
                self.pane_mut(side).set_marked(&path, marked);
                Outcome::Done
            }
            None => Outcome::Error("empty-pane".to_string()),
        }
    }

    /// Переключение активной панели по имени — для протокола (`panel right`).
    pub fn dispatch_switch(&mut self, side: Side) -> Outcome {
        self.active = side;
        Outcome::Done
    }

    pub fn set_hidden(&mut self, show: bool) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_show_hidden(show);
        Outcome::Done
    }

    pub fn set_filter(&mut self, text: &str) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_filter(text.to_string());
        Outcome::Done
    }

    /// Курсор по номеру строки с единицы, как в текстовом экране.
    pub fn set_cursor_row(&mut self, row: usize) -> Outcome {
        let side = self.active;
        let last = self.pane(side).rows().len().saturating_sub(1);
        let index = row.saturating_sub(1).min(last);
        self.pane_mut(side).set_cursor(index);
        Outcome::Done
    }

    /// Клик мышью по строке панели: сначала панель становится активной (иначе
    /// клик по «не той» панели двигал бы курсор в другой), потом курсор встаёт
    /// на строку. Номер строки — тот же, что видит человек: с единицы, как в `screen`.
    pub fn click_at(&mut self, side: Side, row: usize) -> Outcome {
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.set_cursor_row(row)
    }

    /// Клик по кнопке диалога: то же, что `answer <id>`, но с проверкой id.
    pub fn click_choice(&mut self, id: &str) -> Outcome {
        if self.dialog.is_none() {
            return Outcome::Error("no-dialog".to_string());
        }
        match Choice::from_id(id) {
            Some(choice) => {
                if self
                    .dialog
                    .as_ref()
                    .map(|dialog| dialog.choices.contains(&choice))
                    .unwrap_or(false)
                {
                    self.dialog_choose(choice)
                } else {
                    Outcome::Error(format!("no-such-choice: {id}"))
                }
            }
            None => Outcome::Error(format!("unknown-choice: {id}")),
        }
    }

    /// Колесо: прокрутить активную панель на `delta` строк (`wheel down 3`).
    /// Курсор подтягивается только если иначе уехал бы с экрана — правило TC.
    pub fn scroll(&mut self, delta: isize) -> Outcome {
        // Открытый просмотр — то, что видно: колесо листает его, а не список под ним.
        if self.viewer.is_some() {
            return self.viewer_scroll(delta);
        }
        let side = self.active;
        let rows = self.window_rows;
        self.pane_mut(side).scroll_by(delta, rows);
        Outcome::Done
    }

    /// Сортировка по ключу с явным направлением (`sort size desc` в протоколе).
    pub fn set_sort(&mut self, key: SortKey, ascending: bool) -> Outcome {
        let side = self.active;
        let mut spec = self.pane(side).sort();
        spec.key = key;
        spec.ascending = ascending && key.has_direction();
        self.pane_mut(side).set_sort(spec);
        self.remember_view(side);
        Outcome::Done
    }

    // ---- Остатки операций ----------------------------------------------

    /// Остатки прерванных операций (`.tn-part-*`) в панели — то, что не должно
    /// исчезать молча: файл наш, но данные в нём неполные (`FS-SAFETY.md` §1.5).
    pub fn leftover_parts(&self, side: Side) -> Vec<PathBuf> {
        ops::leftover_parts(self.pane(side).location())
    }

    /// Убрать остатки в обеих панелях. Только по явной команде человека:
    /// приложение само не решает, что чужой `.tn-part-*` ему больше не нужен.
    pub fn clean_parts(&mut self) -> Outcome {
        let mut removed = Vec::new();
        for side in [Side::Left, Side::Right] {
            for path in self.leftover_parts(side) {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed.push(path),
                    Err(error) => {
                        self.stats.errors += 1;
                        return Outcome::Error(format!(
                            "{}: {}",
                            path.display(),
                            error
                        ));
                    }
                }
            }
        }
        self.last_op = Some(LastOp {
            kind: "clean-parts",
            report: OpReport {
                files: removed.len(),
                ..OpReport::default()
            },
        });
        if removed.is_empty() {
            Outcome::Error("parts-none".to_string())
        } else {
            Outcome::Done
        }
    }

    // ---- Операции ------------------------------------------------------

    /// Что берём в операцию: отмеченное, а если отметок нет — строку под курсором.
    /// `..` не берётся никогда: это переход.
    pub fn selection(&self, side: Side) -> Vec<PathBuf> {
        let pane = self.pane(side);
        let marked = pane.marked();
        if !marked.is_empty() {
            return marked.iter().map(|entry| entry.path().to_path_buf()).collect();
        }
        match pane.cursor_entry() {
            Some(entry) if entry.kind() != EntryKind::Parent => vec![entry.path().to_path_buf()],
            _ => Vec::new(),
        }
    }

    /// Каталог назначения — вторая панель (`FS-SAFETY.md` и TC: «в другую панель»).
    pub fn destination_dir(&self, side: Side) -> PathBuf {
        self.pane(side.other()).location().to_path_buf()
    }

    // ---- Меню и палитра ------------------------------------------------

    // ---- Настройка клавиш ----------------------------------------------

    pub fn keys_screen(&self) -> Option<&KeySettings> {
        self.keys.as_ref()
    }

    /// Строки экрана: команда, основная клавиша, признак дефолта.
    pub fn keys_rows(&self) -> Vec<KeyRow> {
        self.keys
            .as_ref()
            .map(|screen| screen.rows(&self.map))
            .unwrap_or_default()
    }

    pub fn keys_open(&mut self) -> Outcome {
        self.dialog = None;
        self.menu = None;
        self.palette = None;
        self.keys = Some(KeySettings::default());
        Outcome::Done
    }

    pub fn keys_close(&mut self) -> Outcome {
        self.keys = None;
        Outcome::Done
    }

    pub fn keys_move(&mut self, delta: isize) -> Outcome {
        let count = self.keys_rows().len();
        if let Some(screen) = self.keys.as_mut() {
            screen.move_selection(delta, count);
        }
        Outcome::Done
    }

    pub fn keys_capture(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = true;
            screen.message = None;
            Outcome::Done
        } else {
            Outcome::Error("keys-closed".to_string())
        }
    }

    pub fn keys_cancel_capture(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = false;
            screen.message = None;
        }
        Outcome::Done
    }

    /// Привязать клавишу к команде под подсветкой. Отобранная клавиша, если была,
    /// названа в сообщении: молча отбирать чужие привязки нельзя.
    /// Прочитать привязки из файла настроек. Испорченные строки не глотаются:
    /// они превращаются в сообщение, которое видно в экране клавиш и в `state`.
    fn load_keys(&mut self) {
        match tn_fs::config::read(&self.keys_path) {
            Ok(None) => {}
            Ok(Some(text)) => {
                let (map, problems) = tn_core::key_config::parse(&text);
                self.map = map;
                if !problems.is_empty() {
                    self.keys_note = Some(format!("настройки: {}", problems.join("; ")));
                }
            }
            Err(error) => {
                self.keys_note = Some(format!("настройки не прочитаны: {}", error.code()));
            }
        }
    }

    /// Записать привязки: только отличия от умолчаний, атомарной заменой.
    fn save_keys(&mut self) {
        let text = tn_core::key_config::to_text(&self.map);
        match tn_fs::config::write(&self.keys_path, &text) {
            Ok(()) => self.keys_note = None,
            Err(error) => {
                self.keys_note = Some(format!("настройки не сохранены: {}", error.code()));
            }
        }
    }

    /// Где лежат привязки клавиш: путь виден агенту в `state`.
    pub fn keys_path(&self) -> &Path {
        &self.keys_path
    }

    pub fn keys_note(&self) -> Option<&str> {
        self.keys_note.as_deref()
    }

    pub fn keys_bind(&mut self, text: &str) -> Outcome {
        if self.keys.is_none() {
            return Outcome::Error("keys-closed".to_string());
        }
        let Some(command) = self
            .keys
            .as_ref()
            .and_then(|screen| screen.selected_row(&self.map))
            .map(|row| row.command)
        else {
            return Outcome::Error("keys-empty".to_string());
        };
        let Some(chord) = Chord::parse(text) else {
            if let Some(screen) = self.keys.as_mut() {
                screen.message = Some(format!("клавиша не разобрана: {text}"));
            }
            return Outcome::Error(format!("unknown-key: {text}"));
        };
        let outcome = self.map.rebind(command, chord);
        let message = match outcome.displaced {
            Some(other) => format!(
                "{} → {} (отобрана у «{}»)",
                menu::title(command),
                chord.label(),
                menu::title(other)
            ),
            None => format!("{} → {}", menu::title(command), chord.label()),
        };
        if let Some(screen) = self.keys.as_mut() {
            screen.capturing = false;
            screen.message = Some(message);
        }
        self.save_keys();
        Outcome::Done
    }

    /// `Delete` в экране: вернуть команде дефолтные привязки.
    pub fn keys_reset(&mut self) -> Outcome {
        let Some(command) = self
            .keys
            .as_ref()
            .and_then(|screen| screen.selected_row(&self.map))
            .map(|row| row.command)
        else {
            return Outcome::Error("keys-empty".to_string());
        };
        self.map.reset(command);
        if let Some(screen) = self.keys.as_mut() {
            screen.message = Some(format!("{} — привязки по умолчанию", menu::title(command)));
        }
        self.save_keys();
        Outcome::Done
    }

    pub fn keys_set_filter(&mut self, text: &str) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.query.push_str(&text.to_lowercase());
            screen.selected = 0;
        }
        Outcome::Done
    }

    pub fn keys_backspace(&mut self) -> Outcome {
        if let Some(screen) = self.keys.as_mut() {
            screen.query.pop();
            screen.selected = 0;
        }
        Outcome::Done
    }

    pub fn menu(&self) -> Option<MenuState> {
        self.menu
    }

    pub fn palette(&self) -> Option<&PaletteState> {
        self.palette.as_ref()
    }

    pub fn menu_open(&mut self) -> Outcome {
        self.palette = None;
        self.menu = Some(MenuState {
            section: 0,
            item: 0,
            context: false,
        });
        Outcome::Done
    }

    /// Открыть меню на конкретном разделе: так делает клик по меню-бару.
    pub fn menu_open_at(&mut self, section: usize) -> Outcome {
        self.palette = None;
        self.keys = None;
        let last = menu::SECTIONS.len().saturating_sub(1);
        self.menu = Some(MenuState {
            section: section.min(last),
            item: 0,
            context: false,
        });
        Outcome::Done
    }

    /// `Shift+F10`: меню на элементе под курсором. Разделы — только те, что
    /// имеют смысл для файла (`menu::CONTEXT_SECTIONS`), курсор панели при
    /// этом не сдвигается: меню открывается там, где человек стоит.
    pub fn menu_open_context(&mut self) -> Outcome {
        self.palette = None;
        let mut indices = menu::context_indices();
        indices.retain(|index| *index < menu::SECTIONS.len());
        let first = indices.first().copied().unwrap_or(0);
        self.menu = Some(MenuState {
            section: first,
            item: 0,
            context: true,
        });
        Outcome::Done
    }

    pub fn menu_close(&mut self) -> Outcome {
        self.menu = None;
        Outcome::Done
    }

    pub fn menu_section(&mut self, delta: isize) -> Outcome {
        let Some(state) = self.menu.as_mut() else {
            return Outcome::Done;
        };
        let nav = if state.context {
            menu::context_indices()
        } else {
            (0..menu::SECTIONS.len()).collect()
        };
        if nav.is_empty() {
            return Outcome::Done;
        }
        let position = nav
            .iter()
            .position(|index| *index == state.section)
            .unwrap_or(0) as isize;
        let next = wrap(position + delta, nav.len() as isize) as usize;
        state.section = nav[next];
        state.item = 0;
        Outcome::Done
    }

    pub fn menu_move(&mut self, delta: isize) -> Outcome {
        if let Some(state) = self.menu.as_mut() {
            let count = menu_items(state.section).len() as isize;
            if count > 0 {
                state.item = wrap(state.item as isize + delta, count);
            }
        }
        Outcome::Done
    }

    /// Выполнить подсвеченный пункт. Меню закрывается — как в TC.
    pub fn menu_run(&mut self) -> Outcome {
        if self.menu.is_none() {
            return Outcome::Error("menu-closed".to_string());
        }
        let Some(command) = self.menu_selected_command() else {
            return Outcome::Error("menu-empty".to_string());
        };
        match command {
            MenuItem::Command(command) => {
                self.menu = None;
                self.dispatch(command)
            }
            MenuItem::Pending(command) => {
                Outcome::Error(format!("not-implemented: {}", command.id()))
            }
        }
    }

    /// Имя элемента, на котором открыто контекстное меню: агенту нужно
    /// знать, к чему относится меню, не сверяясь с отдельным `state.panes`.
    /// Строка `..` целью не считается — там меню открывается «на каталоге».
    pub fn menu_target(&self) -> String {
        if !self.menu.map(|state| state.context).unwrap_or(false) {
            return "null".to_string();
        }
        match self.pane(self.active).cursor_entry() {
            Some(entry) if entry.kind() != EntryKind::Parent => {
                format!("\"{}\"", escape(&entry.name().to_string_lossy()))
            }
            _ => "null".to_string(),
        }
    }


    pub fn menu_lines(&self) -> Vec<String> {
        let section = self.menu.map(|state| state.section).unwrap_or(0);
        menu::render(&self.map, section)
    }

    /// Меню для окна: строки с пометкой выбора и заголовком раздела, который
    /// выпадающему списку не нужен. Текст тот же, что у `menu_lines`.
    pub fn menu_view(&self) -> Vec<menu::MenuLine> {
        let (section, item) = self
            .menu
            .map(|state| (state.section, state.item))
            .unwrap_or((0, usize::MAX));
        menu::render_view(&self.map, section, item)
    }

    /// Что выполнит `Enter` в меню прямо сейчас. Одна точка правды и для выбора,
    /// и для `menu_run`: иначе подсветка и действие расходятся (баг со скриншота).
    pub fn menu_selected_command(&self) -> Option<MenuItem> {
        let state = self.menu?;
        menu_items(state.section).get(state.item).copied()
    }

    pub fn bottom_bar(&self) -> Vec<String> {
        menu::bottom_bar(&self.map)
    }

    pub fn palette_open(&mut self) -> Outcome {
        self.menu = None;
        self.palette = Some(PaletteState::default());
        Outcome::Done
    }

    pub fn palette_type(&mut self, text: &str) -> Outcome {
        if let Some(palette) = self.palette.as_mut() {
            palette.query.push_str(&text.to_lowercase());
        }
        Outcome::Done
    }

    /// Установить запрос целиком — так его задаёт протокол и будущее поле ввода.
    pub fn palette_set(&mut self, query: &str) -> Outcome {
        self.menu = None;
        self.palette = Some(PaletteState {
            query: query.to_string(),
        });
        Outcome::Done
    }

    pub fn palette_matches(&self) -> Vec<menu::PaletteItem> {
        let query = self
            .palette
            .as_ref()
            .map(|palette| palette.query.clone())
            .unwrap_or_default();
        menu::palette(&self.map, &query)
    }

    /// Enter в палитре: выполняется первый подходящий пункт.
    pub fn palette_run(&mut self) -> Outcome {
        let first = self
            .palette_matches()
            .first()
            .map(|item| item.command);
        match first {
            Some(command) => {
                self.palette = None;
                self.dispatch(command)
            }
            None => Outcome::Error("palette-empty".to_string()),
        }
    }

    // ---- Просмотр (F3) -------------------------------------------------

    /// Открыть просмотр файла под курсором активной панели.
    pub fn open_view(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Dir || entry.kind() == EntryKind::Parent {
            return Outcome::Error(format!("is-a-directory: {}", entry.path().display()));
        }
        self.open_view_path(entry.path())
    }

    /// Открыть просмотр конкретного файла: одна дверь для `F3`, `Enter` и протокола.
    pub fn open_view_path(&mut self, path: &Path) -> Outcome {
        match tn_fs::read_text(path) {
            Ok(file) => {
                self.viewer = Some(Viewer {
                    path: file.path,
                    lines: file.lines,
                    scroll: 0,
                    bytes: file.bytes,
                    truncated: file.truncated,
                    binary: file.binary,
                    crlf: file.crlf,
                    bom: file.bom,
                    lossy: file.lossy,
                    query: String::new(),
                    hit: None,
                });
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    pub fn viewer(&self) -> Option<&Viewer> {
        self.viewer.as_ref()
    }

    /// Заголовок просмотра: путь и что показано не всё.
    pub fn viewer_title(&self) -> Option<String> {
        let viewer = self.viewer.as_ref()?;
        let mut title = format!(
            "{} — {} строк, {}",
            viewer.path().display(),
            viewer.line_count(),
            human_size(viewer.bytes)
        );
        if viewer.binary() {
            title.push_str(" · двоичный");
        }
        if viewer.truncated() {
            title.push_str(" · показано начало");
        }
        if viewer.crlf() {
            title.push_str(" · CRLF");
        }
        if let Some(hit) = viewer.hit() {
            title.push_str(&format!(" · найдено в строке {hit}"));
        }
        Some(title)
    }

    /// Видимые строки просмотра — протоколу и окну одинаково.
    pub fn viewer_rows(&self) -> Vec<String> {
        match self.viewer.as_ref() {
            Some(viewer) => viewer.rows(self.viewer_rows_count()),
            None => Vec::new(),
        }
    }

    /// Сколько строк файла видно: столько же, сколько строк панели, минус заголовок.
    fn viewer_rows_count(&self) -> usize {
        self.window_rows.saturating_sub(1).max(1)
    }

    pub fn viewer_scroll(&mut self, delta: isize) -> Outcome {
        let visible = self.viewer_rows_count();
        match self.viewer.as_mut() {
            Some(viewer) => {
                viewer.scroll_by(delta, visible);
                Outcome::Done
            }
            None => Outcome::Error("no-viewer".to_string()),
        }
    }

    /// Поиск в просмотре: без учёта регистра, от начала файла. Найденная строка
    /// ставится в верх окна — человек видит её, а не догадывается о ней.
    pub fn viewer_search(&mut self, query: &str) -> Outcome {
        if query.trim().is_empty() {
            return Outcome::Error("empty-query".to_string());
        }
        let visible = self.viewer_rows_count();
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        viewer.query = query.to_string();
        let needle = query.to_lowercase();
        match viewer
            .lines
            .iter()
            .position(|line| line.to_lowercase().contains(&needle))
        {
            Some(index) => {
                viewer.hit = Some(index + 1);
                viewer.scroll_to(index + 1, visible);
                Outcome::Done
            }
            None => {
                viewer.hit = None;
                Outcome::Error("no-match".to_string())
            }
        }
    }

    pub fn viewer_close(&mut self) -> Outcome {
        match self.viewer.take() {
            Some(_) => Outcome::Done,
            None => Outcome::Error("no-viewer".to_string()),
        }
    }

    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.clipboard.as_ref()
    }

    /// `Ctrl+C` / `Ctrl+X`: в буфер идёт то, что отмечено, иначе строка под курсором.
    pub fn clipboard_set(&mut self, cut: bool) -> Outcome {
        let side = self.active;
        let paths = self.selection(side);
        if paths.is_empty() {
            self.clipboard = None;
            return Outcome::Error("nothing-selected".to_string());
        }
        self.clipboard = Some(Clipboard { paths, cut });
        Outcome::Done
    }

    pub fn clipboard_clear(&mut self) -> Outcome {
        self.clipboard = None;
        Outcome::Done
    }

    /// `Ctrl+V`: вставка в текущий каталог активной панели.
    pub fn paste(&mut self, policy: ConflictPolicy) -> Outcome {
        let side = self.active;
        let Some(clipboard) = self.clipboard.clone() else {
            return Outcome::Error("clipboard-empty".to_string());
        };
        let destination = self.pane(side).location().to_path_buf();
        let outcome = self.transfer(
            if clipboard.cut { "cut-paste" } else { "copy-paste" },
            &clipboard.paths,
            &destination,
            policy,
            clipboard.cut,
        );
        // Буфер сдвигается не здесь, а когда задача кончится (`drain_jobs`):
        // вставка теперь идёт в очереди, и «уже прошло» в этот момент ещё неправда.
        outcome
    }

    pub fn last_op(&self) -> Option<&LastOp> {
        self.last_op.as_ref()
    }

    pub fn copy_selection(&mut self, policy: ConflictPolicy) -> Outcome {
        let side = self.active;
        let sources = self.selection(side);
        let destination = self.destination_dir(side);
        self.transfer("copy", &sources, &destination, policy, false)
    }

    pub fn move_selection(&mut self, policy: ConflictPolicy) -> Outcome {
        let side = self.active;
        let sources = self.selection(side);
        let destination = self.destination_dir(side);
        self.transfer("move", &sources, &destination, policy, true)
    }

    pub fn delete_selection(&mut self, mode: DeleteMode) -> Outcome {
        let side = self.active;
        let sources = self.selection(side);
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        self.finish_with_trash("delete", sources.len(), mode == DeleteMode::Trash, |cancel| {
            ops::remove(&sources, mode, cancel)
        })
    }

    pub fn create_dir_here(&mut self, name: &str) -> Outcome {
        let side = self.active;
        let dir = self.pane(side).location().to_path_buf();
        let result = ops::create_dir(&dir, name);
        self.after_change("mkdir", result.map(|path| {
            let report = OpReport {
                dirs: 1,
                created: vec![path.clone()],
                ..OpReport::default()
            };
            (path, report)
        }))
    }

    pub fn create_file_here(&mut self, name: &str) -> Outcome {
        let side = self.active;
        let dir = self.pane(side).location().to_path_buf();
        let result = ops::create_file(&dir, name);
        self.after_change("touch", result.map(|path| {
            let report = OpReport {
                files: 1,
                created: vec![path.clone()],
                ..OpReport::default()
            };
            (path, report)
        }))
    }

    pub fn rename_cursor(&mut self, new_name: &str) -> Outcome {
        let side = self.active;
        let Some(path) = self.pane(side).cursor_path().map(Path::to_path_buf) else {
            return Outcome::Error("empty-pane".to_string());
        };
        let result = ops::rename_in_place(&path, new_name);
        let from = path.clone();
        self.after_change("rename", result.map(|path| {
            let report = OpReport {
                files: 1,
                moved: vec![(from.clone(), path.clone())],
                ..OpReport::default()
            };
            (path, report)
        }))
    }

    // ---- Диалоги --------------------------------------------------------

    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    pub fn dialog_open(&mut self, dialog: Dialog) -> Outcome {
        let title = dialog.title.clone();
        self.dialog = Some(dialog);
        Outcome::Question(title)
    }

    pub fn dialog_type(&mut self, text: &str) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog.as_mut()
            && dialog.has_input()
        {
            dialog.insert(text);
            if dialog.is_filter() {
                filter = Some(dialog.text.clone());
            }
        }
        if let Some(text) = filter {
            // Список меняется под пальцами: фильтр применяется на каждый символ,
            // а не после `Enter` — иначе быстрый фильтр не быстрый.
            self.pane_mut(self.active).set_filter(text);
        }
        Outcome::Done
    }

    /// Стрелка в поле диалога: каретка на букву влево или вправо.
    pub fn dialog_move_caret(&mut self, left: bool) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.move_caret(left);
        }
        Outcome::Done
    }

    /// Выделить всё поле диалога: следующим набором текст заменяется целиком.
    pub fn dialog_select_all(&mut self) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.select_all();
        }
        Outcome::Done
    }

    pub fn dialog_backspace(&mut self) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.backspace();
            if dialog.is_filter() {
                filter = Some(dialog.text.clone());
            }
        }
        if let Some(text) = filter {
            self.pane_mut(self.active).set_filter(text);
        }
        Outcome::Done
    }

    pub fn dialog_move_choice(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.move_choice(delta);
        }
        Outcome::Done
    }

    /// `Escape`: закрыть диалог. Ожидающая операция при этом не выполняется.
    ///
    /// У быстрого фильтра `Esc` — это «снять фильтр»: фильтр, который нельзя
    /// убрать той же клавишей, что и поставил, бесполезен (`KEYS.md` §6).
    pub fn dialog_cancel(&mut self) -> Outcome {
        let was_filter = self.dialog.as_ref().is_some_and(Dialog::is_filter);
        self.dialog = None;
        self.pending_op = None;
        if was_filter {
            self.pane_mut(self.active).set_filter(String::new());
        }
        Outcome::Done
    }

    pub fn dialog_accept(&mut self) -> Outcome {
        match self.dialog.as_ref().and_then(Dialog::selected_choice) {
            Some(choice) => self.dialog_choose(choice),
            None => Outcome::Error("dialog-empty".to_string()),
        }
    }

    /// Выбор кнопки: одна и та же дверь для мыши, `Enter`, стрелок и протокола.
    pub fn dialog_choose(&mut self, choice: Choice) -> Outcome {
        let Some(dialog) = self.dialog.clone() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if !dialog.choices.contains(&choice) {
            return Outcome::Error(format!("bad-choice: {}", choice.id()));
        }
        self.dialog = None;
        if matches!(choice, Choice::Cancel | Choice::No) {
            self.pending_op = None;
            if dialog.is_filter() {
                self.pane_mut(self.active).set_filter(String::new());
            }
            return Outcome::Done;
        }
        let reusable = matches!(dialog.kind, DialogKind::Name(_) | DialogKind::Mask(_));
        let outcome = match dialog.kind {
            DialogKind::Name(NameAction::CreateDir) => self.create_dir_here(&dialog.text),
            DialogKind::Name(NameAction::CreateFile) => self.create_file_here(&dialog.text),
            DialogKind::Name(NameAction::Rename) => self.rename_cursor(&dialog.text),
            DialogKind::Mask(MaskAction::Mark) => self.mark_mask(&dialog.text),
            DialogKind::Mask(MaskAction::Unmark) => self.unmark_mask(&dialog.text),
            DialogKind::Confirm(action) => {
                let mode = match action {
                    ConfirmAction::TrashDelete => DeleteMode::Trash,
                    ConfirmAction::PermanentDelete => DeleteMode::Permanent,
                };
                self.delete_selection(mode)
            }
            DialogKind::Conflict => self.resolve_conflict(choice),
            // Фильтр применён на набор: «Ок» только закрывает поле.
            DialogKind::Filter => Outcome::Done,
        };
        // Ошибка ввода не должна съедать введённое: диалог открывается снова с тем же текстом.
        if reusable && matches!(outcome, Outcome::Error(_)) {
            self.dialog = Some(dialog);
        }
        outcome
    }

    fn transfer(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
    ) -> Outcome {
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        self.run_transfer(kind, sources, destination, policy, moving)
    }

    /// Передача ставится в очередь, а не выполняется здесь: поток интерфейса не ждёт
    /// диск (M6, I12). Итог придёт в `drain_jobs` — с `wait` его дождётся агент,
    /// а человек увидит прогресс в строке состояния.
    fn run_transfer(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
    ) -> Outcome {
        let id = self.jobs.enqueue(
            kind,
            moving,
            sources.to_vec(),
            destination.to_path_buf(),
            policy,
        );
        self.stats.scans += 0;
        Outcome::Queued(id)
    }

    /// Подтянуть очередь без команды: так `state` и `screen` видят свежий прогресс,
    /// а не тот, что был на прошлой команде.
    ///
    /// Разбирает всё до конца: протокол обязан быть повторяемым, а «половина
    /// ответов» зависела бы от скорости машины.
    pub fn tick(&mut self) {
        let _ = self.drain_jobs();
        self.apply_scans();
    }

    /// Подтянуть очередь и чтение с бюджетом времени — для кадра окна.
    ///
    /// В отличие от `tick`, разбирает столько ответов, сколько успевает за `budget`,
    /// и говорит, осталось ли что-то (`Tick::more`). Кадр не стоит, пока очередь
    /// ответов кончается: остаток достанется следующему кадру.
    ///
    /// Здесь же смотрится отпечаток каталога активной панели: чужой файл появляется
    /// в списке без `F2`. В протоколе этого нет намеренно — иначе `screen` перестал
    /// бы быть повторяемым.
    pub fn tick_budgeted(&mut self, budget: Duration) -> Tick {
        let start = Instant::now();
        let mut tick = Tick::default();
        loop {
            let mut moved = false;
            if let Some(answer) = self.scans.poll_one() {
                self.apply_answer(answer);
                tick.batches += 1;
                moved = true;
            }
            if let Some(finished) = self.jobs.poll_one() {
                if let Some(outcome) = self.take_job_result(finished) {
                    self.last_job = Some(outcome);
                }
                tick.jobs += 1;
                moved = true;
            }
            if !moved || start.elapsed() >= budget {
                break;
            }
        }
        self.poll_watch();
        tick.more = self.has_pending_work();
        tick
    }

    /// Есть ли работа, ради которой стоит просить следующий кадр.
    pub fn has_pending_work(&self) -> bool {
        self.jobs.open() > 0 || self.has_pending_scans()
    }

    /// Сравнить отпечаток каталога активной панели с прошлым — не чаще, чем раз
    /// в `WATCH_EVERY`. Изменился — перечитать панель тем же путём, что `F2`.
    pub fn poll_watch(&mut self) -> bool {
        if self.last_watch.elapsed() < WATCH_EVERY {
            return false;
        }
        self.watch_now()
    }

    /// То же без оглядки на интервал: так тест проверяет реакцию, не полагаясь
    /// на часы.
    pub fn watch_now(&mut self) -> bool {
        self.last_watch = Instant::now();
        let side = self.active;
        let path = self.pane(side).location().to_path_buf();
        // Пока предыдущее чтение этой панели не применилось, второй запрос только
        // добавил бы поколение и отбросил уже пришедшие партии.
        if self.pending_scans.iter().any(|pending| pending.side == side) {
            return false;
        }
        let changed = match &self.watch {
            Some(stamp) if stamp.path() == path.as_path() => stamp.changed(),
            // Панель уехала в другой каталог: сравнивать нечего, отпечаток новый.
            _ => false,
        };
        self.watch = Some(DirStamp::take(&path));
        if !changed {
            return false;
        }
        self.request_scan(side, &path, false, false);
        true
    }

    /// Забрать готовые задачи. Конфликт не ошибка: он открывает диалог и запоминает
    /// остаток работы, чтобы ответ продолжил операцию с того же места.
    ///
    /// Вызывается из `dispatch` и из отрисовки: у очереди нет своего цикла событий,
    /// её двигает тот, кто пришёл за состоянием.
    pub fn drain_jobs(&mut self) -> Option<Outcome> {
        let mut last = None;
        while let Some(finished) = self.jobs.poll_one() {
            if let Some(outcome) = self.take_job_result(finished) {
                last = Some(outcome);
            }
        }
        if let Some(outcome) = &last {
            self.last_job = Some(outcome.clone());
        }
        last
    }

    /// Разобрать один итог задачи.
    ///
    /// Вынесено отдельной функцией, потому что у итога два потребителя: команда
    /// (`drain_jobs` — разбирает всё до конца) и кадр окна (`tick_budgeted` —
    /// разбирает столько, сколько успевает за бюджет). Правила применения у них
    /// обязаны быть одни, иначе `wait` и окно покажут разное.
    fn take_job_result(&mut self, finished: jobs::Finished) -> Option<Outcome> {
        {
            // Счёт размера: ничего не менялось, поэтому нет ни журнала отмены,
            // ни `last_op` — только число, которое теперь видно в строке.
            if let Some(size) = finished.measure.clone() {
                self.measured.insert(size.path.clone(), size.bytes);
                if self.measuring.as_deref() == Some(size.path.as_path()) {
                    self.measuring = None;
                }
                return Some(Outcome::Done);
            }
            // Отмена — тоже задача очереди, но её отчёт говорит не о данных, а о
            // возврате: её журнал не касается, и в `last_op` ей не место.
            if let Some(undone) = finished.undo.clone() {
                self.refresh_both();
                return Some(match (undone.is_clean(), finished.result.as_ref()) {
                    (true, _) => Outcome::Done,
                    (false, _) => Outcome::Error(format!(
                        "undo-partial: {}",
                        undone
                            .failed
                            .first()
                            .map(|(path, why)| format!("{} — {why}", path.display()))
                            .unwrap_or_default()
                    )),
                });
            }
            match finished.result {
                Ok(report) => {
                    self.remember_op(finished.kind, report.clone());
                    self.remember_undo(finished.kind, &report, finished.trash);
                    self.refresh_both();
                    // Вырезанное переживает вставку только пока она не удалась:
                    // иначе второй Ctrl+V «вернул» бы уже перенесённые файлы.
                    if finished.kind == "cut-paste" && report.pending.is_none() && !report.canceled {
                        let still_there = finished.sources.iter().all(|path| path.exists());
                        if !still_there {
                            self.clipboard = None;
                        }
                    }
                    if let Some(pending) = report.pending.clone() {
                        let index = finished
                            .sources
                            .iter()
                            .position(|path| *path == pending.source)
                            .unwrap_or(0);
                        self.pending_op = Some(PendingOp {
                            kind: finished.kind,
                            moving: finished.moving,
                            remaining: finished.sources[index..].to_vec(),
                            destination: finished.destination.clone(),
                        });
                        let dialog = Dialog::conflict(
                            &pending.source.display().to_string(),
                            &pending.destination.display().to_string(),
                            pending.both_dirs,
                        );
                        return Some(self.dialog_open(dialog));
                    }
                    Some(report_outcome(
                        finished.kind,
                        &report,
                        finished.sources.len(),
                    ))
                }
                Err(error) => {
                    self.stats.errors += 1;
                    self.refresh_both();
                    Some(Outcome::Error(format!("{}: {error}", error.code())))
                }
            }
        }
    }

    /// Дождаться, пока очередь опустеет. Возвращает итог последней задачи;
    /// открывшийся диалог обрывает ожидание — иначе агент ждал бы ответа от себя.
    pub fn wait_jobs(&mut self, timeout: Duration) -> Outcome {
        let start = Instant::now();
        loop {
            let _ = self.drain_jobs();
            // Диалог обрывает ожидание: ответ придёт следующей командой, а не от себя.
            if self.dialog.is_some() || self.jobs.open() == 0 {
                return self.take_last_job();
            }
            if start.elapsed() >= timeout {
                return Outcome::Error("timeout".to_string());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Итог последней законченной задачи — один раз: следующий `wait` не повторяет
    /// ответ, который уже прозвучал.
    fn take_last_job(&mut self) -> Outcome {
        self.last_job.take().unwrap_or(Outcome::Done)
    }

    /// Отмена задачи по номеру: идущую останавливает движок, ждущую снимает очередь.
    pub fn cancel_job(&mut self, id: u64) -> Outcome {
        match self.jobs.cancel(id) {
            Cancel::Unknown => Outcome::Error(format!("no-such-job: {id}")),
            Cancel::Stopping => Outcome::Done,
            Cancel::NeverStarted(finished) => match finished.result {
                Ok(report) => report_outcome(finished.kind, &report, finished.sources.len()),
                Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
            },
        }
    }

    /// Пауза не начинает новые задачи; идущая доходит до конца (как в TC).
    pub fn pause_jobs(&mut self) -> Outcome {
        self.jobs.pause();
        Outcome::Done
    }

    pub fn resume_jobs(&mut self) -> Outcome {
        self.jobs.resume();
        Outcome::Done
    }

    fn resolve_conflict(&mut self, choice: Choice) -> Outcome {
        let Some(pending) = self.pending_op.take() else {
            return Outcome::Error("no-pending-operation".to_string());
        };
        let (policy, apply_all) = match choice {
            Choice::Overwrite => (ConflictPolicy::Overwrite, false),
            Choice::Skip => (ConflictPolicy::Skip, false),
            Choice::KeepBoth => (ConflictPolicy::KeepBoth, false),
            Choice::Merge => (ConflictPolicy::Merge, false),
            Choice::OverwriteAll => (ConflictPolicy::Overwrite, true),
            Choice::SkipAll => (ConflictPolicy::Skip, true),
            other => return Outcome::Error(format!("bad-choice: {}", other.id())),
        };

        if apply_all {
            let remaining = pending.remaining.clone();
            return self.run_transfer(
                pending.kind,
                &remaining,
                &pending.destination,
                policy,
                pending.moving,
            );
        }

        // Ответ касается одного элемента: он идёт своей задачей, а остаток —
        // следующей. Очередь FIFO, поэтому порядок тот же, и про следующий
        // конфликт движок спросит снова (политика остатка — `Ask`).
        let Some(head) = pending.remaining.first().cloned() else {
            return Outcome::Done;
        };
        let first = self.run_transfer(
            pending.kind,
            &[head],
            &pending.destination,
            policy,
            pending.moving,
        );
        let rest: Vec<PathBuf> = pending.remaining[1..].to_vec();
        if rest.is_empty() {
            return first;
        }
        self.run_transfer(
            pending.kind,
            &rest,
            &pending.destination,
            ConflictPolicy::Ask,
            pending.moving,
        );
        first
    }

    /// Общий хвост операции: прогон, отчёт, перечитывание панелей.
    ///
    /// Режим удаления известен здесь, потому что от него зависит, попадёт ли
    /// удалённое в журнал отмены как восстановимое или как потерянное навсегда.
    fn finish_with_trash<F>(
        &mut self,
        kind: &'static str,
        planned: usize,
        trash: bool,
        run: F,
    ) -> Outcome
    where
        F: FnOnce(&CancelToken) -> Result<OpReport, FsError>,
    {
        let cancel = CancelToken::new();
        match run(&cancel) {
            Ok(report) => {
                let outcome = report_outcome(kind, &report, planned);
                self.remember_op(kind, report.clone());
                self.remember_undo(kind, &report, trash);
                self.refresh_both();
                outcome
            }
            Err(error) => {
                self.stats.errors += 1;
                self.refresh_both();
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    fn after_change(
        &mut self,
        kind: &'static str,
        result: Result<(PathBuf, OpReport), FsError>,
    ) -> Outcome {
        match result {
            Ok((_path, report)) => {
                let outcome = report_outcome(kind, &report, 1);
                self.remember_op(kind, report.clone());
                self.remember_undo(kind, &report, false);
                self.refresh_both();
                outcome
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    fn remember_op(&mut self, kind: &'static str, report: OpReport) {
        self.last_op = Some(LastOp { kind, report });
    }

    /// Глубина журнала отмены: десять шагов — это столько, сколько человек ещё
    /// помнит, что делал, и столько, сколько не жалко держать в памяти.
    const UNDO_DEPTH: usize = 10;

    /// Записать операцию в журнал отмены.
    ///
    /// Решение принимается по отчёту, а не по намерению: прерванная операция
    /// (конфликт, отмена) в журнал целиком не попадает — её отчёт неполон, и
    /// обещать по нему отмену значило бы обещать наугад. При этом первая
    /// половина прерванной операции запоминается в `pending_undo` и склеивается
    /// с продолжением.
    fn remember_undo(&mut self, kind: &str, report: &OpReport, trash: bool) {
        if report.canceled {
            // Отменённая на середине операция оставила и сделанное, и `.tn-part-*`;
            // честнее сказать «эту отменить нельзя», чем вернуть половину.
            self.pending_undo = None;
            self.undo_gap = Some(format!("{kind}: прервано, вернуть нельзя"));
            return;
        }
        let plan = match self.pending_undo.take() {
            Some(mut pending) => {
                pending.merge(UndoPlan::from_report(kind, report, trash));
                pending
            }
            None => UndoPlan::from_report(kind, report, trash),
        };
        if report.pending.is_some() {
            // Ещё не конец: ждём продолжения после ответа в диалоге.
            self.pending_undo = Some(plan);
            return;
        }
        if plan.is_empty() {
            return;
        }
        self.undo_gap = None;
        self.undo_log.push(plan);
        if self.undo_log.len() > Self::UNDO_DEPTH {
            self.undo_log.remove(0);
        }
    }

    /// Сколько шагов можно отменить — для строки состояния и `state`.
    pub fn undo_steps(&self) -> usize {
        self.undo_log.len()
    }

    /// Что отменится следующим `Ctrl+Z` — имя операции и сколько путей.
    pub fn undo_next(&self) -> Option<(String, usize, bool)> {
        self.undo_log
            .last()
            .map(|plan| (plan.kind.clone(), plan.item_count(), plan.is_complete()))
    }

    /// `Ctrl+Z`: отменить последнюю операцию.
    ///
    /// Отмена — такая же файловая работа, поэтому идёт в очередь: у неё есть
    /// прогресс, её можно прервать, и она не держит интерфейс. Пустой журнал —
    /// это не «ничего не произошло», а названный ответ агенту.
    pub fn undo(&mut self) -> Outcome {
        let Some(plan) = self.undo_log.pop() else {
            return match &self.undo_gap {
                Some(gap) => Outcome::Error(format!("undo-gap: {gap}")),
                None => Outcome::Error("nothing-to-undo".to_string()),
            };
        };
        // Отменяем то, что можно, и запоминаем, что осталось невозвратным: `Ctrl+Z`
        // не должен делать вид, что вернул всё.
        self.undo_gap = plan.blocked_note();
        let id = self.jobs.enqueue_undo(plan);
        Outcome::Queued(id)
    }

    /// После операции перечитываются обе панели: источник мог опустеть, назначение —
    /// наполниться. Ждать этот скан некому и незачем: он применяется, когда придёт
    /// (`apply_scans`), а панель до тех пор показывает прежний список.
    fn refresh_both(&mut self) {
        for side in [Side::Left, Side::Right] {
            let path = self.pane(side).location().to_path_buf();
            self.request_scan(side, &path, false, false);
        }
    }

    fn sort(&mut self, side: Side, key: SortKey) -> Outcome {
        self.pane_mut(side).set_sort_key(key);
        self.remember_view(side);
        Outcome::Done
    }

    /// Текстовый экран (`docs/HEADLESS.md` §4).
    pub fn render(&self) -> String {
        self.render_opts(false)
    }

    /// `screen --sizes`: те же строки плюс колонки размера и даты изменения.
    pub fn render_opts(&self, sizes: bool) -> String {
        let mut out = String::new();
        out.push_str(&self.header(Side::Left));
        out.push('\n');
        out.push_str(&self.header(Side::Right));
        out.push('\n');
        for side in [Side::Left, Side::Right] {
            out.push_str(&format!("---- {} ----\n", side.id()));
            out.push_str(&self.render_pane(side, sizes));
        }
        out.push_str("----\n");
        out.push_str(&self.status());
        out.push('\n');
        out
    }

    /// Экран просмотра (`F3`) для протокола: заголовок, видимые строки, подсказка.
    pub fn render_viewer(&self) -> String {
        let Some(viewer) = self.viewer.as_ref() else {
            return "none\n".to_string();
        };
        let mut out = String::new();
        if let Some(title) = self.viewer_title() {
            out.push_str(&title);
            out.push('\n');
        }
        for row in self.viewer_rows() {
            out.push_str(&row);
            out.push('\n');
        }
        out.push_str(&format!(
            "-- строка {} из {} · Esc закрыть",
            viewer.scroll() + 1,
            viewer.line_count().max(1)
        ));
        out.push('\n');
        out
    }

    fn header(&self, side: Side) -> String {
        let pane = self.pane(side);
        let role = if side == self.active { "ACTIVE" } else { "      " };
        let arrow = if pane.sort().ascending { '↑' } else { '↓' };
        let filter = format!(
            "\"{}\"",
            if pane.filter().is_empty() { "-" } else { pane.filter() }
        );
        let suffix = if side == self.active { "" } else { "  (inactive)" };
        format!(
            "{role} {name}  {path}  sort={key}{arrow}  filter={filter}{suffix}",
            name = side.id(),
            path = pane.location().display(),
            key = pane.sort().key.id(),
        )
    }

    fn render_pane(&self, side: Side, sizes: bool) -> String {
        let pane = self.pane(side);
        let rows = pane.rows();
        let cursor = pane.cursor();
        let mut out = String::new();
        if rows.is_empty() {
            return out;
        }

        // Окно — из панели, а не «вокруг курсора»: иначе колесо было бы не видно.
        let mut window = pane.clone();
        window.ensure_visible(RENDER_WINDOW);
        let start = window.scroll();
        let end = (start + RENDER_WINDOW).min(rows.len());

        if start > 0 {
            out.push_str("   ...\n");
        }
        for (index, entry) in rows.iter().enumerate().take(end).skip(start) {
            let cursor_mark = if index == cursor { '>' } else { ' ' };
            let mark = if pane.is_marked_row(index) { '*' } else { ' ' };
            let hidden = if entry.is_hidden() { 'h' } else { ' ' };
            let name = display_name(entry);
            if sizes {
                out.push_str(&format!(
                    "{cursor_mark}{number:>4}{mark}{hidden} {name:<32} {size:>10}  {time}\n",
                    number = index + 1,
                    size = if entry.is_dir() {
                        match self.measured.get(entry.path()) {
                            Some(bytes) => bytes.to_string(),
                            None => "<dir>".to_string(),
                        }
                    } else {
                        entry.size().to_string()
                    },
                    time = entry
                        .modified()
                        .map(format_time)
                        .unwrap_or_else(|| "-".to_string()),
                ));
            } else {
                out.push_str(&format!(
                    "{cursor_mark}{number:>4}{mark}{hidden} {name}\n",
                    number = index + 1,
                ));
            }
        }
        if end < rows.len() {
            out.push_str("   ...\n");
        }
        out
    }

    fn status(&self) -> String {
        let pane = self.pane(self.active);
        let position = if pane.rows().is_empty() {
            0
        } else {
            pane.cursor() + 1
        };
        let tabs = self.tabs(self.active);
        let mut status = format!(
            "status: {side} {position}/{total} · marks {marks} ({size}) · jobs {jobs} · tabs {tab}/{count}",
            side = self.active.id(),
            total = pane.rows().len(),
            marks = pane.marked_count(),
            size = human_size(pane.marked_bytes()),
            jobs = self.open_jobs(),
            tab = tabs.active_index() + 1,
            count = tabs.count(),
        );
        // Счёт размера идёт в фоне; «считаю» — это то, что человек вправе знать,
        // иначе прочерк в колонке выглядит как «тут ничего нет».
        if let Some(path) = &self.measuring {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            status.push_str(&format!(" · считаю размер: {name}"));
        }
        status
    }

    /// Сколько операций начато и не закончено. Двигатель синхронный, поэтому
    /// незавершённым бывает ровно одно: то, что ждёт ответа на конфликт.
    /// Раньше здесь стоял литерал `0` — то есть строка состояния врала.
    /// Незавершённые работы: очередь плюс перенос, ждущий ответа о конфликте.
    /// Оба — «работа не закончена», и статус обязан видеть и то, и другое.
    pub fn open_jobs(&self) -> usize {
        self.jobs.open() + usize::from(self.pending_op.is_some())
    }

    /// Есть ли запрошенные, но ещё не применённые чтения каталогов.
    pub fn has_pending_scans(&self) -> bool {
        !self.pending_scans.is_empty()
    }

    pub fn current_job(&self) -> Option<jobs::Current> {
        self.jobs.current()
    }

    /// Снимок панели для вьюхи: имена, размеры, даты и три флага строки.
    ///
    /// Вьюха не должна ходить в `Pane` и решать, что такое отметка или курсор:
    /// `tn-shell` отдаёт готовые строки, `tn-ui` только раскладывает их в роли.
    pub fn snapshot(&self, side: Side) -> PaneSnapshot {
        let pane = self.pane(side);
        let cursor = pane.cursor();
        PaneSnapshot {
            path: pane.location().display().to_string(),
            active: self.active == side,
            filter: pane.filter().to_string(),
            scroll: pane.scroll(),
            rows: pane
                .rows()
                .iter()
                .enumerate()
                .map(|(index, entry)| RowSnapshot {
                    name: display_name(entry),
                    size: if entry.is_dir() {
                        match self.measured.get(entry.path()) {
                            Some(bytes) => human_size(*bytes),
                            None => "<dir>".to_string(),
                        }
                    } else {
                        human_size(entry.size())
                    },
                    date: entry
                        .modified()
                        .map(format_time)
                        .unwrap_or_else(|| "-".to_string()),
                    kind: entry.kind(),
                    cursor: index == cursor,
                    marked: pane.is_marked_row(index),
                    hidden: entry.is_hidden(),
                })
                .collect(),
        }
    }

    /// Состояние машиной, для агентов: одна строка JSON.
    pub fn state_json(&self) -> String {
        fn pane_json(pane: &Pane, tabs: &TabbedPane, active: bool) -> String {
            format!(
                "{{\"path\":\"{}\",\"cursor\":{},\"scroll\":{},\"rows\":{},\"filter\":\"{}\",\"sort\":\"{}\",\"ascending\":{},\"hidden\":{},\"tabs\":{{\"count\":{},\"active\":{}}},\"history\":{{\"length\":{},\"index\":{}}},\"marks\":{{\"count\":{},\"bytes\":{}}},\"active\":{}}}",
                escape(&pane.location().display().to_string()),
                pane.cursor(),
                pane.scroll(),
                pane.rows().len(),
                escape(pane.filter()),
                pane.sort().key.id(),
                pane.sort().ascending,
                pane.show_hidden(),
                tabs.count(),
                tabs.active_index(),
                pane.history().len(),
                pane.history_index(),
                pane.marked_count(),
                pane.marked_bytes(),
                active
            )
        }
        let dialog_state = match &self.dialog {
            Some(dialog) => format!(
                "{{\"kind\":\"{}\",\"title\":\"{}\",\"prompt\":\"{}\",\"text\":\"{}\",\"choices\":[{}],\"selected\":\"{}\",\"context\":{}}}",
                dialog_kind_id(dialog.kind),
                escape(&dialog.title),
                escape(&dialog.prompt),
                escape(&dialog.text),
                dialog
                    .choices
                    .iter()
                    .map(|choice| format!("\"{}\"", choice.id()))
                    .collect::<Vec<_>>()
                    .join(","),
                dialog.selected_choice().map(Choice::id).unwrap_or("-"),
                match &dialog.context {
                    Some(context) => format!("\"{}\"", escape(context)),
                    None => "null".to_string(),
                }
            ),
            None => "null".to_string(),
        };
        let menu_state = match self.menu {
            Some(state) => format!(
                "{{\"section\":{},\"section_id\":\"{}\",\"item\":{},\"context\":{},\"target\":{}}}",
                state.section,
                menu::SECTIONS
                    .get(state.section)
                    .map(|section| section.id)
                    .unwrap_or(""),
                state.item,
                state.context,
                self.menu_target()
            ),
            None => "null".to_string(),
        };
        let palette_state = match &self.palette {
            Some(palette) => format!(
                "{{\"query\":\"{}\",\"matches\":{}}}",
                escape(&palette.query),
                self.palette_matches().len()
            ),
            None => "null".to_string(),
        };
        let keys_state = match &self.keys {
            Some(screen) => format!(
                "{{\"selected\":{},\"command\":\"{}\",\"label\":\"{}\",\"capturing\":{},\"filter\":\"{}\",\"rows\":{},\"message\":{}}}",
                screen.selected,
                self.keys_rows()
                    .get(screen.selected)
                    .map(|row| row.command.id())
                    .unwrap_or("-"),
                self.keys_rows()
                    .get(screen.selected)
                    .and_then(|row| row.chord)
                    .map(|chord| chord.label())
                    .unwrap_or_default(),
                screen.capturing,
                escape(&screen.query),
                self.keys_rows().len(),
                match &screen.message {
                    Some(message) => format!("\"{}\"", escape(message)),
                    None => "null".to_string(),
                }
            ),
            None => "null".to_string(),
        };
        let clipboard = match &self.clipboard {
            Some(clip) => format!(
                "{{\"mode\":\"{}\",\"count\":{}}}",
                if clip.cut { "cut" } else { "copy" },
                clip.paths.len()
            ),
            None => "null".to_string(),
        };
        let last_op = match &self.last_op {
            Some(last) => format!(
                "{{\"kind\":\"{}\",\"files\":{},\"dirs\":{},\"bytes\":{},\"skipped\":{},\"pending\":{}}}",
                last.kind,
                last.report.files,
                last.report.dirs,
                last.report.bytes,
                last.report.skipped.len(),
                match &last.report.pending {
                    Some(pending) => format!("\"{}\"", escape(&pending.destination.display().to_string())),
                    None => "null".to_string(),
                }
            ),
            None => "null".to_string(),
        };
        // Очередь задач: агент видит и «сколько открыто», и «где сейчас» —
        // одно число `jobs` в статусе недостаточно, чтобы отменить нужное.
        let current = match self.jobs.current() {
            Some(job) => format!(
                "{{\"id\":{},\"kind\":\"{}\",\"moving\":{},\"files_done\":{},\"files_total\":{},\"bytes_done\":{},\"bytes_total\":{}}}",
                job.id, job.kind, job.moving, job.files_done, job.files_total, job.bytes_done, job.bytes_total
            ),
            None => "null".to_string(),
        };
        // Журнал отмены: агент видит, сколько шагов помнит сессия и что вернёт
        // следующий `undo` — иначе `Ctrl+Z` был бы игрой в угадайку.
        let undo = format!(
            "{{\"steps\":{},\"next\":{},\"gap\":{}}}",
            self.undo_log.len(),
            match self.undo_next() {
                Some((kind, count, complete)) => format!(
                    "{{\"kind\":\"{}\",\"items\":{},\"complete\":{}}}",
                    escape(&kind),
                    count,
                    complete
                ),
                None => "null".to_string(),
            },
            match &self.undo_gap {
                Some(gap) => format!("\"{}\"", escape(gap)),
                None => "null".to_string(),
            }
        );
        let viewer_state = match &self.viewer {
            Some(viewer) => format!(
                "{{\"path\":\"{}\",\"lines\":{},\"scroll\":{},\"bytes\":{},\"binary\":{},\"truncated\":{},\"crlf\":{},\"bom\":{},\"lossy\":{},\"query\":\"{}\",\"hit\":{}}}",
                escape(&viewer.path().display().to_string()),
                viewer.line_count(),
                viewer.scroll(),
                viewer.bytes(),
                viewer.binary(),
                viewer.truncated(),
                viewer.crlf(),
                viewer.bom(),
                viewer.lossy(),
                escape(viewer.query()),
                match viewer.hit() {
                    Some(hit) => hit.to_string(),
                    None => "null".to_string(),
                }
            ),
            None => "null".to_string(),
        };
        let open_ids: Vec<String> = self.jobs.open_ids().iter().map(u64::to_string).collect();
        let jobs = format!(
            "{{\"open\":{},\"queued\":{},\"done\":{},\"paused\":{},\"open_ids\":[{}],\"current\":{}}}",
            self.open_jobs(),
            self.jobs.queued(),
            self.jobs.finished_count(),
            self.jobs.paused(),
            open_ids.join(","),
            current
        );
        format!(
            "{{\"active\":\"{}\",\"left\":{},\"right\":{},\"dialog\":{},\"menu\":{},\"palette\":{},\"keys\":{},\"clipboard\":{},\"last_op\":{},\"undo\":{},\"jobs\":{},\"viewer\":{},\"keys_config\":\"{}\",\"keys_note\":{},\"stats\":{{\"scans\":{},\"navigations\":{},\"entries\":{},\"errors\":{},\"stale\":{}}}}}",
            self.active.id(),
            pane_json(self.left.active(), &self.left, self.active == Side::Left),
            pane_json(self.right.active(), &self.right, self.active == Side::Right),
            dialog_state,
            menu_state,
            palette_state,
            keys_state,
            clipboard,
            last_op,
            undo,
            jobs,
            viewer_state,
            escape(&self.keys_path.display().to_string()),
            match &self.keys_note {
                Some(note) => format!("\"{}\"", escape(note)),
                None => "null".to_string(),
            },
            self.stats.scans,
            self.stats.navigations,
            self.stats.entries_seen,
            self.stats.errors,
            self.stats.stale
        )
    }
}

/// Имя как на экране: каталоги с завершающей `/`, как в `docs/HEADLESS.md` §4.
fn display_name(entry: &tn_core::entry::FileEntry) -> String {
    if entry.is_dir() || entry.kind() == EntryKind::Parent {
        format!("{}/", entry.display())
    } else {
        entry.display().to_string()
    }
}

/// Дата без внешних зависимостей: `2026-11-29 14:07` в UTC — стабильно для диффов.
fn format_time(time: std::time::SystemTime) -> String {
    let secs = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => return "1969-12-31 23:59".to_string(),
    };
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// Гражданская дата из числа дней от 1970-01-01 (алгоритм Х. Хиннанта).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Что ответить на операцию: конфликт и отмена должны быть слышны, а не тонуть в `ok`.
fn report_outcome(kind: &str, report: &OpReport, planned: usize) -> Outcome {
    let _ = (kind, planned);
    if let Some(pending) = &report.pending {
        return Outcome::Error(format!("needs-decision: {}", pending.destination.display()));
    }
    // Отмена и остаток называются вместе: человек должен увидеть и то, что работа
    // прервана, и то, что в каталоге теперь лежит недописанный `.tn-part-*`.
    if report.canceled {
        return match report.parts_left.first() {
            Some(part) => Outcome::Error(format!("canceled; parts-left: {}", part.display())),
            None => Outcome::Error("canceled".to_string()),
        };
    }
    if let Some(part) = report.parts_left.first() {
        return Outcome::Error(format!("parts-left: {}", part.display()));
    }
    Outcome::Done
}

/// Размер для строки состояния: байты без дроби, дальше одна цифра после точки.
fn human_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if value < KIB * KIB {
        return format!("{:.1} KiB", value / KIB);
    }
    if value < KIB * KIB * KIB {
        return format!("{:.1} MiB", value / (KIB * KIB));
    }
    format!("{:.1} GiB", value / (KIB * KIB * KIB))
}

/// Что в разделе меню можно выбрать: разделители и заглушки плана пропускаются.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Пункт меню: рабочий или запланированный. Различие нужно и выбору, и `menu_run`.
pub enum MenuItem {
    /// Пункт делает работу.
    Command(Command),
    /// Пункт есть в меню, но помечен `(не реализовано)`.
    Pending(Command),
}

impl MenuItem {
    /// Команда, которую пункт означает, независимо от готовности.
    pub fn command(self) -> Command {
        match self {
            MenuItem::Command(command) | MenuItem::Pending(command) => command,
        }
    }
}

fn dialog_kind_id(kind: DialogKind) -> &'static str {
    match kind {
        DialogKind::Name(NameAction::CreateDir) => "create-dir",
        DialogKind::Name(NameAction::CreateFile) => "create-file",
        DialogKind::Name(NameAction::Rename) => "rename",
        DialogKind::Mask(MaskAction::Mark) => "mark-mask",
        DialogKind::Mask(MaskAction::Unmark) => "unmark-mask",
        DialogKind::Confirm(ConfirmAction::TrashDelete) => "confirm-delete",
        DialogKind::Confirm(ConfirmAction::PermanentDelete) => "confirm-delete-permanent",
        DialogKind::Conflict => "conflict",
        DialogKind::Filter => "filter",
    }
}

fn menu_items(section: usize) -> Vec<MenuItem> {
    let Some(section) = menu::SECTIONS.get(section) else {
        return Vec::new();
    };
    section
        .entries
        .iter()
        .filter_map(|entry| match entry {
            menu::MenuEntry::Item(command) => Some(MenuItem::Command(*command)),
            menu::MenuEntry::Pending(command) => Some(MenuItem::Pending(*command)),
            _ => None,
        })
        .collect()
}

fn wrap(value: isize, count: isize) -> usize {
    if count <= 0 {
        return 0;
    }
    (((value % count) + count) % count) as usize
}

fn parent_of(path: &Path) -> Option<PathBuf> {
    path.parent().map(Path::to_path_buf)
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tn-shell-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    #[test]
    fn a_scan_that_arrives_after_the_pane_moved_elsewhere_is_dropped() {
        // Правило I3 на настоящей оболочке: два перехода подряд, ответ на первый
        // приходит позже (или раньше — неважно) и не имеет права подменить панель.
        let dir = work_dir("stale");
        let first = dir.join("first");
        let second = dir.join("second");
        std::fs::create_dir_all(&first).expect("первый");
        std::fs::create_dir_all(&second).expect("второй");
        std::fs::write(first.join("only-in-first.txt"), b"a").expect("файл");
        std::fs::write(second.join("one.txt"), b"b").expect("файл");
        std::fs::write(second.join("two.txt"), b"c").expect("файл");

        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.request_scan(Side::Left, &first, true, false);
        shell.request_scan(Side::Left, &second, true, false);
        shell.settle_scans();

        assert_eq!(shell.pane(Side::Left).location(), second);
        let names: Vec<String> = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        assert!(names.contains(&"one.txt".to_string()), "{names:?}");
        assert!(
            !names.contains(&"only-in-first.txt".to_string()),
            "ответ про первый каталог не применился: {names:?}"
        );
        assert_eq!(shell.stats.stale, 1, "отброшенный ответ посчитан, а не забыт");
    }

    #[test]
    fn the_viewer_shows_the_file_and_keeps_its_scroll_inside_it() {
        // `F3` — это слой над панелями: файл читается целиком (в пределе),
        // прокрутка не уезжает в пустоту, а состояние остаётся панели.
        let dir = work_dir("viewer");
        let file = dir.join("log.txt");
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        std::fs::write(&file, text.as_bytes()).expect("файл");
        std::fs::write(dir.join("a.txt"), b"x").expect("файл списка");

        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        let cursor = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .position(|entry| entry.display() == "log.txt")
            .expect("файл в списке");
        assert_eq!(shell.set_cursor_row(cursor + 1), Outcome::Done);

        assert_eq!(shell.open_view(), Outcome::Done);
        let viewer = shell.viewer().expect("просмотр открыт");
        assert_eq!(viewer.line_count(), 30);
        assert!(!viewer.binary() && !viewer.truncated());
        assert!(shell.viewer_rows()[0].ends_with("line 1"), "{:?}", shell.viewer_rows());

        // Прокрутка: вниз на 3, потом «в самый низ», потом «выше начала».
        let _ = shell.viewer_scroll(3);
        assert_eq!(shell.viewer().expect("открыт").scroll(), 3);
        let _ = shell.dispatch(Command::CursorLast);
        let scroll = shell.viewer().expect("открыт").scroll();
        assert!(scroll > 3, "End уводит к концу файла: {scroll}");
        let visible = shell.viewer_rows().len();
        assert!(
            scroll + visible >= 30,
            "окно просмотра достаёт до последней строки: {scroll} + {visible}"
        );
        let _ = shell.dispatch(Command::CursorFirst);
        assert_eq!(shell.viewer().expect("открыт").scroll(), 0);
        let _ = shell.dispatch(Command::CursorDown);
        assert_eq!(
            shell.viewer().expect("открыт").scroll(),
            1,
            "стрелка листает файл, а не двигает курсор панели"
        );

        // Курсор панели за время просмотра не сдвинулся: просмотр — слой.
        assert_eq!(shell.pane(Side::Left).cursor(), cursor);
    }

    #[test]
    fn escape_closes_the_viewer_before_it_touches_the_filter() {
        // Порядок `Esc` (I20): верхний слой закрывается первым. Иначе `Esc`
        // из просмотра снимал бы фильтр панели под ним — и человек терял бы вид.
        let dir = work_dir("viewer-esc");
        std::fs::write(dir.join("a.txt"), b"alpha\nbeta\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        shell.pane_mut(Side::Left).set_filter("a".to_string());

        let cursor = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .position(|entry| entry.display() == "a.txt")
            .expect("файл под фильтром");
        assert_eq!(shell.set_cursor_row(cursor + 1), Outcome::Done);
        assert_eq!(shell.open_view(), Outcome::Done);

        assert_eq!(shell.press("escape"), Outcome::Done);
        assert!(shell.viewer().is_none(), "Esc закрыл просмотр");
        assert_eq!(shell.pane(Side::Left).filter(), "a", "фильтр не тронут");

        // Второй `Esc` — уже про фильтр, потому что просмотра больше нет.
        assert_eq!(shell.press("escape"), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).filter(), "");
    }

    #[test]
    fn the_viewer_finds_a_line_and_says_when_there_is_none() {
        let dir = work_dir("viewer-search");
        let file = dir.join("log.txt");
        std::fs::write(&file, b"alpha\nBETA\ngamma\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_view_path(&file), Outcome::Done);

        assert_eq!(shell.viewer_search("beta"), Outcome::Done, "регистр не важен");
        assert_eq!(shell.viewer().expect("открыт").hit(), Some(2));
        assert_eq!(shell.viewer_search("delta"), Outcome::Error("no-match".to_string()));
        assert_eq!(shell.viewer().expect("открыт").hit(), None, "промах не оставляет следа");
    }

    #[test]
    fn the_menu_highlight_follows_the_item_that_enter_runs() {
        // Скриншот: меню открыто, ни один пункт не подсвечен, а `Enter` выполнял
        // «Просмотр». Проверяем связку целиком: строка с `selected` — это тот
        // пункт, который `menu_run` возьмёт.
        let left = work_dir("menu-left");
        let right = work_dir("menu-right");
        let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        let _ = shell.dispatch(Command::MenuOpen);

        for step in 0..4 {
            if step > 0 {
                let _ = shell.menu_move(1);
            }
            let view = shell.menu_view();
            assert!(view[0].header, "первая строка — заголовок раздела: {view:?}");
            let selected: Vec<&menu::MenuLine> =
                view.iter().filter(|line| line.selected).collect();
            assert_eq!(selected.len(), 1, "выбран ровно один пункт: {view:?}");
            let command = shell
                .menu_selected_command()
                .expect("пункт под выбором")
                .command();
            assert!(
                selected[0].text.contains(menu::title(command)),
                "подсвечено {:?}, а Enter выполнит {}",
                selected[0].text,
                command.id()
            );
        }
    }

    #[test]
    fn marks_of_one_pane_are_not_visible_in_the_other() {
        // Обе панели стоят в одном каталоге — так было на скриншоте, где отметки
        // выглядели красными в обеих. Снимок каждой панели отвечает только за себя.
        let dir = work_dir("marks-side");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();

        let _ = shell.dispatch_switch(Side::Right);
        let _ = shell.dispatch(Command::MarkDownExtend);
        let _ = shell.dispatch(Command::MarkDownExtend);

        let marked = |side: Side| -> Vec<String> {
            shell
                .snapshot(side)
                .rows
                .into_iter()
                .filter(|row| row.marked)
                .map(|row| row.name)
                .collect()
        };
        assert_eq!(marked(Side::Left), Vec::<String>::new(), "левая панель чиста");
        assert_eq!(marked(Side::Right).len(), 2, "отмечено в правой");
    }

    #[test]
    fn a_closed_tab_comes_back() {
        // `Ctrl+Alt+T`: закрытая вкладка возвращается, а когда возвращать нечего —
        // это ошибка, а не тишина.
        let left = work_dir("reopen-left");
        let right = work_dir("reopen-right");
        let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
        shell.settle_scans();

        let _ = shell.dispatch(Command::NewTab);
        shell.settle_scans();
        assert_eq!(shell.tabs(Side::Left).count(), 2);
        let _ = shell.dispatch(Command::CloseTab);
        assert_eq!(shell.tabs(Side::Left).count(), 1);
        assert_eq!(shell.tabs(Side::Left).closed_count(), 1, "закрытие запомнено");

        let _ = shell.dispatch(Command::ReopenTab);
        shell.settle_scans();
        assert_eq!(shell.tabs(Side::Left).count(), 2, "вкладка вернулась");
        assert_eq!(shell.tabs(Side::Left).closed_count(), 0, "история закрытий пуста");

        match shell.dispatch(Command::ReopenTab) {
            Outcome::Error(code) => assert_eq!(code, "no-closed-tab"),
            other => panic!("ожидалась ошибка, пришло {other:?}"),
        }
    }

    #[test]
    fn a_rename_dialog_replaces_the_name_instead_of_appending_to_it() {
        // Поле переименования открывается с готовым именем и выделением, поэтому
        // набор заменяет имя. Раньше `insert` дописывал, и `renamed` давало
        // `banana.txtrenamed` — файл с таким именем, а не переименование.
        let dir = work_dir("rename");
        std::fs::write(dir.join("banana.txt"), b"x").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        let _ = shell.set_cursor_row(2);
        let rows = shell.pane(Side::Left).rows();
        assert_eq!(
            rows.get(shell.pane(Side::Left).cursor()).map(|entry| entry.display().to_string()),
            Some("banana.txt".to_string())
        );

        match shell.dispatch(Command::Rename) {
            Outcome::Question(title) => assert_eq!(title, "Переименовать"),
            other => panic!("ожидался диалог имени, пришло {other:?}"),
        }
        assert_eq!(
            shell.dialog().map(|dialog| dialog.text.clone()),
            Some("banana.txt".to_string()),
            "имя подставлено"
        );
        assert!(
            shell.dialog().map(Dialog::has_selection).unwrap_or(false),
            "и выделено целиком"
        );

        shell.dialog_type("renamed");
        let _ = shell.dialog_accept();
        shell.settle_scans();

        assert!(dir.join("renamed.txt").exists(), "файл переименован");
        assert!(!dir.join("banana.txt").exists(), "старого имени нет");
        assert!(
            !dir.join("banana.txtrenamed").exists(),
            "и склейки имён тоже нет"
        );
    }

    #[test]
    fn arrows_in_a_dialog_edit_the_field_not_the_pane() {
        // Открытый диалог забирает ввод целиком (I20): `Left`/`Right` в поле имени
        // двигают каретку, а не курсор панели. Раньше они проваливались в биндинги
        // панели — курсор уезжал под диалогом.
        let dir = work_dir("caret");
        for name in ["one.txt", "two.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        let _ = shell.set_cursor_row(2);
        let before = shell.pane(Side::Left).cursor();

        let _ = shell.dispatch(Command::Rename);
        let _ = shell.press("left");
        let _ = shell.press("left");
        assert_eq!(
            shell.pane(Side::Left).cursor(),
            before,
            "курсор панели не двинулся"
        );
        // Переименование открылось с выделенной основой и кареткой на её конце (`one|.txt`),
        // два `Left` уводят каретку на две буквы назад.
        assert_eq!(shell.dialog().map(Dialog::caret), Some(1), "каретка в имени");
        shell.dialog_type("X");
        assert_eq!(
            shell.dialog().map(|dialog| dialog.text.clone()),
            Some("oXne.txt".to_string()),
            "буква встала в каретку, а не в конец"
        );
    }

    #[test]
    fn the_quick_filter_applies_while_you_type_and_esc_takes_it_away() {
        // `Ctrl+S` — диалог, а не отдельный режим ввода: приоритет ввода и порядок
        // `Esc` остаются одни на всё приложение (I20), а список меняется на набор.
        let dir = work_dir("filter");
        for name in ["apple.txt", "banana.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();

        match shell.dispatch(Command::FocusFilter) {
            Outcome::Question(title) => assert_eq!(title, "Быстрый фильтр"),
            other => panic!("ожидался диалог фильтра, пришло {other:?}"),
        }
        shell.dialog_type("app");
        let names: Vec<String> = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        assert!(names.iter().any(|name| name == "apple.txt"), "{names:?}");
        assert!(!names.iter().any(|name| name == "banana.txt"), "{names:?}");
        assert_eq!(shell.pane(Side::Left).filter(), "app", "фильтр уже применён");

        // `Esc` — это «снять фильтр», а не «оставить как было».
        let _ = shell.dialog_cancel();
        assert_eq!(shell.pane(Side::Left).filter(), "", "фильтр снят");
        assert_eq!(shell.pane(Side::Left).rows().len(), 3, "оба файла и `..`");
    }

    #[test]
    fn a_frame_drains_with_a_budget_and_says_when_more_is_waiting() {
        // Кадр окна не разбирает всё подряд: берёт ответы, пока не вышло время,
        // и говорит `more`, чтобы окно попросило следующий кадр.
        let dir = work_dir("frame");
        for name in ["one.txt", "two.txt", "three.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        shell.request_scan(Side::Left, &dir, false, false);

        let start = Instant::now();
        let mut batches = 0usize;
        while start.elapsed() < Duration::from_secs(5) {
            let tick = shell.tick_budgeted(Duration::from_millis(1));
            batches += tick.batches;
            if !tick.more {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(batches >= 1, "партия применена кадром");
        assert!(!shell.has_pending_work(), "работа кончилась");
        assert!(shell.stats().batches >= 1, "счётчик партий виден в stats");
        assert_eq!(shell.pane(Side::Left).rows().len(), 4, "три файла и `..`");
    }

    #[test]
    fn a_file_that_appeared_from_outside_needs_no_refresh_in_the_window() {
        // Отпечаток каталога: чужой файл виден без `F2` (M7). В протоколе этого нет
        // намеренно — там `screen` обязан быть повторяемым.
        let dir = work_dir("watch");
        std::fs::write(dir.join("before.txt"), b"x").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        // Первый взгляд только запоминает отпечаток: сравнивать ещё не с чем.
        assert!(!shell.watch_now(), "первый снимок ничего не перечитывает");
        let before = shell.pane(Side::Left).rows().len();

        std::thread::sleep(Duration::from_millis(5));
        std::fs::write(dir.join("appeared.txt"), b"x").expect("чужой файл");
        assert!(shell.watch_now(), "изменение каталога замечено");
        shell.settle_scans();

        let rows = shell.pane(Side::Left).rows();
        assert_eq!(rows.len(), before + 1, "список перечитан сам");
        assert!(
            rows.iter().any(|entry| entry.display() == "appeared.txt"),
            "новый файл на месте"
        );
        // Второй взгляд без изменений ничего не перечитывает.
        assert!(!shell.watch_now(), "без изменений — без чтения");
    }

    #[test]
    fn the_first_batch_makes_the_pane_live_and_the_rest_extends_it() {
        // Двухфазная выдача (GAPS §5.2): панель показывает первую партию, не
        // дожидаясь конца каталога. Ответы подаются напрямую, поэтому тест не
        // зависит от скорости диска и не ловит гонку.
        let dir = work_dir("batches");
        for name in ["m-one.txt", "m-two.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();

        let epoch = shell.scan_epoch[Side::Left.index()] + 1;
        shell.scan_epoch[Side::Left.index()] = epoch;
        shell.pending_scans.push(PendingScan {
            side: Side::Left,
            path: dir.clone(),
            epoch,
            record: false,
            waiter: true,
            moving: false,
            applied: false,
        });

        // Первая партия: две строки и `..`.
        let batch = |names: &[&str], last: bool| {
            let entries = names
                .iter()
                .map(|name| {
                    tn_core::entry::FileEntry::new(
                        dir.join(name),
                        tn_core::entry::EntryKind::File,
                        1,
                        None,
                        None,
                    )
                })
                .collect();
            scans::Answer::batch(dir.clone(), epoch, entries, last)
        };
        shell.apply_answer(batch(&["m-one.txt", "m-two.txt"], false));
        assert_eq!(shell.pane(Side::Left).rows().len(), 3, "первая партия уже на панели");
        assert!(
            !shell.finished_scans.is_empty(),
            "ожидающий получил ответ на первой партии"
        );
        assert!(shell.has_pending_scans(), "чтение ещё идёт");

        // Курсор стоит на втором файле; следующая партия приносит имена, которые
        // встанут перед ним — курсор обязан остаться на том же файле.
        shell.set_cursor_row(2);
        let before = shell.pane(Side::Left).cursor_path().map(|path| path.to_path_buf());
        shell.apply_answer(batch(&["a-late.txt", "m-one.txt"], false));
        assert_eq!(
            shell.pane(Side::Left).cursor_path().map(|path| path.to_path_buf()),
            before,
            "курсор держится за путь, а не за номер строки"
        );
        assert_eq!(shell.pane(Side::Left).rows().len(), 5, "партии дополняют список");

        // Последняя партия закрывает чтение.
        shell.apply_answer(batch(&["z-last.txt"], true));
        assert_eq!(shell.pane(Side::Left).rows().len(), 6);
        assert!(!shell.has_pending_scans(), "конец чтения снял запрос");
    }

    #[test]
    fn the_window_size_comes_from_the_frontend_and_moves_paging_with_it() {
        // Высокое окно — это не косметика: от числа видимых строк зависит, куда
        // уедет курсор при `PgDn` и удержится ли он в окне при колесе. Раньше
        // модель всегда считала окно из 12 строк (это число протокола), и в
        // высоком окне курсор прятался за нижним краем.
        let dir = work_dir("window-rows");
        for index in 0..60 {
            std::fs::write(dir.join(format!("f{index:02}.txt")), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.window_rows(), 12, "умолчание — окно текстового экрана");

        shell.set_window_rows(30);
        assert_eq!(shell.window_rows(), 30);
        shell.dispatch(Command::PageDown);
        // Строка 0 — `..`: шаг страницы равен числу видимых строк.
        assert_eq!(shell.pane(Side::Left).cursor(), 30, "страница = окно");

        // Колесо держит курсор внутри окна такой же высоты.
        shell.set_cursor_row(45);
        shell.scroll(3);
        let pane = shell.pane(Side::Left);
        assert!(
            pane.cursor() >= pane.scroll() && pane.cursor() < pane.scroll() + 30,
            "курсор в окне из 30 строк: cursor {} scroll {}",
            pane.cursor(),
            pane.scroll()
        );

        // Число строк не выходит за разумные пределы и не обнуляется.
        shell.set_window_rows(0);
        assert_eq!(shell.window_rows(), 1);
        shell.set_window_rows(10_000);
        assert_eq!(shell.window_rows(), 500);
    }

    #[test]
    fn the_hint_line_names_the_marks_and_the_step_undo_would_take() {
        // Строка состояния окна собирается здесь, а не во вьюхе: иначе окно и
        // протокол считали бы по-своему (I16).
        let dir = work_dir("hint");
        std::fs::write(dir.join("a.txt"), b"12345").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.hint_line(), "", "пустая сессия ничего не обещает");

        // Отметка попадает в сводку с весом.
        shell.mark_mask("*.txt");
        assert!(
            shell.hint_line().contains("отмечено 1 (5 B)"),
            "{}",
            shell.hint_line()
        );

        // Создание каталога — шаг, который `Ctrl+Z` уберёт.
        let outcome = shell.create_dir_here("made");
        assert_eq!(outcome, Outcome::Done);
        let hint = shell.hint_line();
        assert!(hint.contains("отменить: mkdir"), "{hint}");

        // Отмена возвращает назад: журнал пуст, обещания нет.
        shell.settle_scans();
        assert_eq!(shell.undo(), Outcome::Queued(1));
        shell.wait_jobs(Duration::from_secs(5));
        assert_eq!(shell.undo_steps(), 0);
        assert!(!dir.join("made").exists(), "созданное убрано отменой");
        assert!(
            !shell.hint_line().contains("отменить"),
            "{}",
            shell.hint_line()
        );
    }

    #[test]
    fn a_failed_scan_reports_the_error_to_the_caller_and_leaves_the_pane_alone() {
        let dir = work_dir("missing");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        let before = shell.pane(Side::Left).location().to_path_buf();
        let outcome = shell.navigate(Side::Left, &dir.join("no-such-dir"));
        assert!(
            matches!(&outcome, Outcome::Error(message) if message.contains("not-found") || message.contains("directory")),
            "ошибка перехода обязана прозвучать: {outcome:?}"
        );
        assert_eq!(
            shell.pane(Side::Left).location(),
            before,
            "неудачный переход не оставляет панель на полпути"
        );
    }
}
