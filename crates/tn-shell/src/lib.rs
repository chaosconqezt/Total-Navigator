//! Оболочка: состояние двух панелей, диспетчер команд и текстовый рендер.
//! Здесь всё поведение (I16): GPUI и TUI — только рендеры; ни `gpui-kit`, ни `std::fs`
//! напрямую — только `tn-fs`.

// Тестам `unwrap`/`expect` разрешены (I26, `docs/INVARIANTS.md`).
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub mod jobs;
/// Типы поиска одинаковых файлов — чтобы двери протокола не заводили свою копию.
pub use tn_fs::dupes;
mod journal;
pub mod scans;
pub mod thumbs;

// Фичи оболочки — по файлам, `Shell` разложен по темам: здесь типы, константы и мелкие
// помощники. Правка в просмотре не пересобирает правку.
mod boot;
mod compare;
mod dialogs;
mod dirsnapshot;
mod dispatch;
mod editor;
pub use editor::ToolbarItem;
/// Окно, в котором открыт текущий модальный диалог оболочки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOwner {
    Main,
    Window(tn_core::winmenu::WindowKind),
}

/// Один открытый диалог: сам диалог, его владелец, фокус и намерение, ради
/// которого он открыт. Намерение живёт в слоте, а не в полях оболочки: два
/// открытых диалога не делят одно `pending_*`.
struct DialogSlot {
    /// Порядковый номер: `state.dialog.id`, растёт с каждым открытием.
    id: u64,
    owner: DialogOwner,
    dialog: Dialog,
    pending: PendingAction,
    /// Фокус сейчас в этом диалоге (ставит окно по фактическому фокусу GPUI).
    focused: bool,
}

/// Что открыватель положил в оболочку ради этого диалога. Сеттеры по-прежнему
/// пишут staging-поля `Shell` ДО `dialog_open`; слот забирает своё в момент
/// открытия — прежние точки записи не меняются.
/// Намерение сравнения: задача сравнения, её источники и назначение,
/// строки диалога передачи (политика, проверка, режим сравнения) и — после
/// завершения задачи — отчёт движка. Живёт в слоте списка сравнения; `Esc`
/// оттуда возвращает в диалог передачи по этим же данным.
#[derive(Clone)]
struct PendingCompare {
    job_id: u64,
    sources: Vec<PathBuf>,
    destination: PathBuf,
    policy_index: usize,
    verify_index: usize,
    content: bool,
    report: Option<tn_fs::treecompare::TreeCompareReport>,
}

enum PendingAction {
    None,
    Pick(Option<PickAction>),
    QueryEdit(Option<QueryEdit>),
    Op(Option<PendingOp>),
    Delete(Option<Vec<tn_fs::Confirmed>>),
    Transfer(Option<Vec<PathBuf>>),
    QuerySave(Option<tn_fs::search::SavedQuery>),
    Editor(Option<EditorIntent>),
    Rename(Option<tn_fs::ops::Snapshot>),
    Split(Option<tn_fs::ops::Snapshot>),
    Join(Option<tn_fs::ops::Snapshot>),
    TrashRestore(Option<Vec<tn_fs::trashcan::RestoreTarget>>),
    Paste(Option<(Vec<tn_fs::Confirmed>, bool)>),
    Shortcut(Option<tn_fs::ops::Snapshot>),
    Properties {
        targets: Vec<PathBuf>,
        snapshots: Vec<tn_fs::ops::Snapshot>,
    },
    MassRename(Option<MassRenameInput>),
    Compare(Option<PendingCompare>),
    RecoveryParts(Vec<tn_fs::Confirmed>),
    RecoveryDismiss(Option<(journal::Intent, String)>),
}
mod history;
mod layout;
mod menus;
mod nav;
mod press;
/// Итог операции словом — общий для `state`, отчёта и протокола.
pub mod props;
mod queue;
mod recovery;
mod render;
mod screens;
/// Список попаданий панелью и сохранённые запросы.
mod search;
pub mod spoken;
mod state;
mod textscreen;
mod textwindow;
mod timefmt;
mod tools;

// Помощники, которые зовут сразу несколько файлов: у них один адрес — корень.
pub(crate) use props::*;
pub(crate) use textscreen::TextScreen;
pub(crate) use textwindow::TextWindow;
pub(crate) use timefmt::*;
mod viewer;
pub mod windowmenu;

pub use editor::Editor;
pub use search::{QueryEdit, SearchPanel};
use viewer::ViewerData;
pub use viewer::{Viewer, ViewerRow};

pub use jobs::Current;
use jobs::{Cancel, Jobs};
use scans::ScanPool;

use std::sync::Arc;

use thumbs::{Stamp, ThumbCache};
use tn_core::clipboard::{NullClipboard, SystemClipboard, unc_text};
use tn_core::command::Command;
use tn_core::dialog::{
    CheckRow, CheckValue, Choice, CompareLine, ConfirmAction, Dialog, DialogKind, MaskAction,
    NameAction, RowGroup,
};
use tn_core::entry::EntryKind;
use tn_core::key_settings::{KeyRow, KeySettings};
use tn_core::keys::{Chord, KeyMap};
use tn_core::menu;
use tn_core::pane::Pane;
use tn_core::sort::{SortKey, SortSpec};
use tn_fs::ops;
use tn_fs::search::{SearchQuery, SearchReport};
use tn_fs::thumb::Thumb;
use tn_fs::{CancelToken, DirStamp, FsError, OpReport, WatchProbe};

// Рендеры не зависят от `tn-fs` напрямую: политики и режимы приходят через оболочку.
pub use tn_fs::ops::{ConflictPolicy, DeleteMode};

/// Подсказки пути для поля ввода: непосредственные каталоги, имя которых начинается
/// с набранного. Чтение каталога — через `tn-fs`, а не `std::fs` вьюхи
/// (`AGENTS.md` §5.4): у окна и панели одно правило про симлинки, ошибки и порядок.
/// Зовётся из фонового исполнителя окна — в рендере этот вызов не живёт.
pub fn path_completions(input: &str, limit: usize) -> Vec<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let ends_with_sep = trimmed.ends_with('/') || trimmed.ends_with('\\');
    let path = Path::new(trimmed);
    let (dir, prefix) = if ends_with_sep {
        (path.to_path_buf(), String::new())
    } else {
        let dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let prefix = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        (dir, prefix)
    };
    // Одна дверь с деревом каталогов: один уровень, симлинки как в панели.
    let mut results = tn_fs::scan_child_directories(&dir).unwrap_or_default();
    results.retain(|entry_path| {
        let name = entry_path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        prefix.is_empty() || name.starts_with(&prefix)
    });
    results.truncate(limit.clamp(1, 200));
    results
}

/// Сколько строк панели печатать в текстовом экране.
const RENDER_WINDOW: usize = 12;

/// Markdown показывается разметкой, а не как обычный текст.
fn is_markdown(path: &Path) -> bool {
    path.extension()
        .map(|ext| {
            matches!(
                ext.to_string_lossy().to_lowercase().as_str(),
                "md" | "markdown"
            )
        })
        .unwrap_or(false)
}

/// Сколько байт просмотр читает в память. Дальше — «показано начало».
/// Число живёт в `tn_fs::TEXT_LIMIT`: у просмотра и правки один и тот же предел,
/// и второе объявление когда-то уже разъехалось (мёртвый `tn-fs/src/text.rs` с 1 МБ).
const VIEW_LIMIT: u64 = tn_fs::TEXT_LIMIT;
/// Сколько просмотренных файлов помнит «Переключить файл».
const VIEW_HISTORY_LIMIT: usize = 30;

/// Ширина окна текста, пока окно не сказало свою: перенос строк считать нечем без неё
/// Число — обычная ширина терминала, а не «на глаз».
pub(crate) const DEFAULT_TEXT_COLS: usize = 80;

/// Сколько байт редактор берёт в буфер. Больше — не редактор, а просмотр.
const EDIT_LIMIT: u64 = tn_fs::TEXT_LIMIT;

/// Файл крупнее этого проверяется не в момент нажатия, а на ближайшем кадре
/// (`CHECK_EVERY`): разбор сотен килобайт на каждую букву сделал бы набор вязким.
const CHECK_NOW_LIMIT: usize = 64 * 1024;

/// Больше этого JSON/TOML не разбирается вовсе: разбор мегабайтов на каждую
/// правку дороже пользы от подсказки. В протоколе это `status: "too-large"`.
/// Предел один и не настраивается — перенос из первой версии (`validation.rs`).
const CHECK_LIMIT: usize = 2 * 1024 * 1024;

/// Сколько времени кадр отдаёт разбору готовых ответов.
/// Каналы несут партии каталогов и итоги задач; на каталоге в 50 тыс. файлов партий
/// десятки, и разобрать всё в одном кадре — заморозить окно. Поэтому кадр берёт по одному
/// ответу и смотрит на часы: остаток достаётся следующему, `Tick::more` говорит, что он нужен.
pub const FRAME_BUDGET: Duration = Duration::from_millis(2);

/// Как часто смотреть на отпечаток каталога активной панели: чаще — лишний `stat` на кадр,
/// реже — файл, положенный извне, появляется в списке не мгновенно, а через это время.
pub const WATCH_EVERY: Duration = Duration::from_millis(400);

/// Как часто перепроверять JSON/TOML правки, пока текст меняется.
/// Разбор идёт по всему файлу, а нажатий в секунду больше, чем нужно разборов; 250 мс — это
/// уже «остановился» (число первой версии, `validation.rs`). Ошибка в строке состояния — не
/// то, ради чего стоит бросать набор (B8).
pub const CHECK_EVERY: Duration = Duration::from_millis(250);

/// Сколько живёт ответ о свободном месте тома: две секунды из первой версии. Место меняется
/// не на каждой клавише, а `df` на сетевом томе может висеть — это и предел частоты вопросов.
pub const FREE_EVERY: Duration = Duration::from_secs(2);

/// Шаги кегля текста в окнах `F3`/`F4`, в процентах: от 50 до 200.
/// Ниже 50 шестьдесят строк неразборчивы, выше 200 в окно влезает три строки — это уже не
/// чтение; шаги редкие в середине и частые по краям. Таблица одна на оба окна и живёт рядом с
/// состоянием, а не в `tn-ui`: нарисованное и протокол обязаны совпадать.
pub const TEXT_ZOOM_STEPS: [u16; 10] = [50, 60, 75, 90, 100, 110, 125, 150, 175, 200];
/// Кегль по умолчанию — 100 %: текст как в панелях, ничего не «прыгает».
pub const TEXT_ZOOM_DEFAULT: u16 = 100;

/// Следующий шаг кегля: `delta = 1` крупнее, `-1` мельче. За границей стоит.
fn zoom_step(current: u16, delta: isize) -> u16 {
    let fallback = TEXT_ZOOM_STEPS
        .iter()
        .position(|step| *step == TEXT_ZOOM_DEFAULT)
        .unwrap_or(0);
    let index = TEXT_ZOOM_STEPS
        .iter()
        .position(|step| *step == current)
        .unwrap_or(fallback) as isize;
    let last = TEXT_ZOOM_STEPS.len() as isize - 1;
    TEXT_ZOOM_STEPS[(index + delta).clamp(0, last) as usize]
}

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
    /// Ответ загружает дочерние каталоги дерева, а не строки обычной панели.
    tree: bool,
    cursor_before_scan: Option<PathBuf>,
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
    /// Блокировка вкладок по номеру: 0 — нет, 1 — полная (переходы запрещены),
    /// 2 — частичная (закрыть нельзя).
    locks: Vec<u8>,
}

/// Сколько закрытых вкладок помнить: столько же, сколько TC в «недавних».
const REOPEN_DEPTH: usize = 10;

impl TabbedPane {
    pub fn new(location: &Path) -> Self {
        Self {
            tabs: vec![Pane::new(location.to_path_buf())],
            active: 0,
            closed: Vec::new(),
            locks: vec![0],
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
        self.locks.insert(index, 0);
        self.active = index;
    }

    /// «Новая вкладка для текущей папки в фоне»: вкладка есть, но активной не
    /// становится — чтобы не уводить человека с того места, где он работает.
    pub fn open_background(&mut self, location: PathBuf) {
        let index = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(index, Pane::new(location));
        self.locks.insert(index, 0);
    }

    /// Замок активной вкладки: `partial` — частичный (только запрет закрытия).
    pub fn toggle_lock(&mut self, partial: bool) -> u8 {
        let index = self.active;
        let wanted = if partial { 2 } else { 1 };
        let current = self.locks.get(index).copied().unwrap_or(0);
        let next = if current == wanted { 0 } else { wanted };
        if let Some(slot) = self.locks.get_mut(index) {
            *slot = next;
        }
        next
    }

    /// Текущая блокировка активной вкладки: 0 / 1 / 2.
    pub fn active_lock(&self) -> u8 {
        self.locks.get(self.active).copied().unwrap_or(0)
    }

    /// Последнюю вкладку не закрываем: панель без вкладки — это не состояние.
    pub fn close(&mut self) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        if self.active_lock() == 2 {
            // Частичная блокировка: отказ не должен менять ни вкладку, ни историю закрытий.
            return false;
        }
        self.closed
            .push(self.tabs[self.active].location().to_path_buf());
        while self.closed.len() > REOPEN_DEPTH {
            self.closed.remove(0);
        }
        self.tabs.remove(self.active);
        if self.active < self.locks.len() {
            self.locks.remove(self.active);
        }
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

    /// Выбрать вкладку по номеру (клик мышью). Отказ — номера нет: окно не должно
    /// менять активную вкладку на несуществующую.
    pub fn select_index(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.active = index;
        true
    }

    /// Переставить вкладку (перетаскивание мышью). Активная переезжает вместе
    /// с ней: перетащил вкладку — работаешь в ней, а не в соседней.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        let count = self.tabs.len();
        if from >= count || to >= count {
            return false;
        }
        if from == to {
            return true;
        }
        let tab = self.tabs.remove(from);
        let lock = self.locks.get(from).copied().unwrap_or(0);
        if from < self.locks.len() {
            self.locks.remove(from);
        }
        self.tabs.insert(to, tab);
        self.locks.insert(to.min(self.locks.len()), lock);
        if self.active == from {
            self.active = to;
        } else if from < self.active && to >= self.active {
            self.active -= 1;
        } else if from > self.active && to <= self.active {
            self.active += 1;
        }
        true
    }

    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    /// Текущая блокировка указанной вкладки: 0 / 1 / 2.
    pub fn lock_at(&self, index: usize) -> u8 {
        self.locks.get(index).copied().unwrap_or(0)
    }

    /// Путь вкладки для отрисовки её ярлыка. `None` означает неверный индекс.
    pub fn path_at(&self, index: usize) -> Option<&Path> {
        self.tabs.get(index).map(Pane::location)
    }
}

/// Операция, которая ждёт ответа на конфликт (`FS-SAFETY.md` §4) или на предупреждение о месте.
#[derive(Clone, Debug)]
struct PendingOp {
    kind: &'static str,
    moving: bool,
    remaining: Vec<PathBuf>,
    /// Снимки выбора для `remaining`, в том же порядке. `None` — остаток пришёл без
    /// снимков (протокол, старый путь), и тогда он сверяется по именам, как раньше.
    confirmed: Option<Vec<tn_fs::Confirmed>>,
    destination: PathBuf,
    policy: ConflictPolicy,
    /// Режим проверки копии исходной задачи: продолжение после конфликта или
    /// предупреждения о месте сверяется так же, как было поставлено.
    verify: tn_fs::ops::VerifyMode,
    /// Что человек видел в диалоге: ответ относится к этому снимку, а не к тому, что по пути сейчас
    seen: Option<tn_fs::ops::Snapshot>,
}

/// Остаток передачи, который ставится в очередь **только после успеха** первого шага.
/// Прежде `resolve_conflict` ставил две независимые задачи сразу: отказ первого файла (например,
/// «назначение изменилось») не мешал остатку продолжить работу, и человек видел «частично» вместо
/// «не сделано».
#[derive(Clone, Debug)]
struct PendingRest {
    /// Номер задачи, за итогом которой следим.
    after: u64,
    kind: &'static str,
    moving: bool,
    sources: Vec<PathBuf>,
    confirmed: Option<Vec<tn_fs::Confirmed>>,
    destination: PathBuf,
    policy: ConflictPolicy,
    /// Режим проверки копии первого шага: остаток сверяется так же, как он.
    verify: tn_fs::ops::VerifyMode,
}

/// Открытое меню: какой раздел и какой пункт подсвечен.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuState {
    pub section: usize,
    pub item: usize,
    /// Подменю «Тема» раскрыто: только у раздела «Конфигурация», пока курсор
    /// на его родителе или вариантах. Закрывается уходом на другой пункт,
    /// стрелкой влево или `Esc`.
    pub submenu: bool,
    /// Меню открыто на элементе под курсором (`Shift+F10`): навигация
    /// остаётся внутри разделов, у которых есть смысл в контексте файла.
    pub context: bool,
}

/// Строка панели, как её увидит вьюха: уже отформатированные размер и дата.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowSnapshot {
    pub name: String,
    /// Полный путь: окно рисует по нему картинку в режиме эскизов.
    pub path: String,
    /// Подпись готовой миниатюры (`PNG 640×480 → 96×72`), если она посчитана.
    pub thumb: Option<String>,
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
    /// Режим вида: в кратком окно рисует только имена (`Ctrl+F1`/`Ctrl+F2`).
    pub view: tn_core::pane::ViewMode,
    /// «Только выделенные»: строки уже отфильтрованы моделью, флаг — для вида.
    pub marked_only: bool,
}

/// Что случится с выбранной строкой списка (`DialogKind::Pick`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PickAction {
    /// Перейти в каталог, выбранный в истории / избранном / цепочке / диске.
    GoTo,
    /// То же, но панель названа заранее: `Alt+F1`/`Alt+F2` выбирают диск для
    /// своей панели, а не для активной (в TC ровно так).
    GoToSide(Side),
    /// Перейти к найденному файлу: каталог файла + курсор на нём (`Alt+F7`).
    SearchHit,
    /// Строка списка сохранённых запросов: `Enter` — запустить.
    SavedQuery,
    /// Открыть на просмотр файл из списка «Переключить файл» (`F2` в окне `F3`).
    ViewFile,
    /// Выбрать кодировку из списка «Другая кодировка» (меню «Кодировка»).
    ViewerEncoding,
    /// Вернуть запись корзины на место: строка списка — исходный путь,
    /// по нему же находится запись. `Enter` на строке — вопрос «вернуть?», а не тихий перенос.
    TrashRestore,
    /// Информационный список: строка — подпись для глаз, `Enter` только закрывает.
    /// Без этого действия общий fallback вёл по тексту подписи как по пути.
    Info,
}

/// Состояние поиска файлов (`Alt+F7`): запрос, номер задачи и последний отчёт. Отчёт живёт
/// дольше задачи — по нему открывается список попаданий, и в него смотрит `state`.
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    pub root: PathBuf,
    pub mask: String,
    pub content: String,
    /// Искать `content` как регулярное выражение. Маска имени при этом остаётся
    /// маской: `*.rs` — глоб, а не выражение с точкой-любым-символом.
    pub regex: bool,
    pub subdirs: bool,
    /// Номер задачи в очереди, пока обход идёт.
    pub job: Option<u64>,
    /// Последний отчёт (переживает закрытие списка).
    pub report: Option<SearchReport>,
    /// Строка о том, что случилось со списком: закрыт, обновлён, запрос сохранён.
    /// Живёт в модели, а не в окне: `state.search.note` и статус читают одно и то же.
    pub note: Option<String>,
}

/// Раскладка панелей — состояние, а не настройка окна.
#[derive(Clone, Copy, Debug)]
pub struct LayoutState {
    /// `true` — панели друг под друга, `false` — рядом.
    pub stacked: bool,
    /// Скрыть неактивную панель: работает на одной панели, вторая не видна.
    pub hide_inactive: bool,
    /// Размеры панелей одинаковые (после ручного перетаскивания — `false`).
    pub equal: bool,
    /// Доля левой панели: `0.5` — поровну. Живёт в модели, а не в окне: границу тянут мышью,
    /// А `state` и протокол обязаны видеть то же число.
    pub split: f64,
}

/// Пределы доли панелей: уже 20 % панель не читается, шире 80 % вторая исчезает.
pub const PANEL_SPLIT_MIN: f64 = 0.2;
pub const PANEL_SPLIT_MAX: f64 = 0.8;
/// Поровну — то же число, что у `PanelsEqualSize` и двойного клика по границе.
pub const PANEL_SPLIT_EQUAL: f64 = 0.5;

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            stacked: false,
            hide_inactive: false,
            equal: true,
            split: PANEL_SPLIT_EQUAL,
        }
    }
}

/// Маски, которые не показываются при включённом списке исключений.
const EXCLUDE_MASKS: &[&str] = &["*~", "*.tmp", "*.bak", "*.swp", ".DS_Store", "Thumbs.db"];

/// Имя файла выделения рядом с каталогом панели (как «Сохранить выделение» в TC).
pub const SELECTION_FILE: &str = "tn-selection.txt";
/// Файл «все колонки» в Юникоде и его ANSI-вариант (`\r\n`, только ASCII).
pub const COLUMNS_FILE: &str = "tn-columns.txt";
pub const COLUMNS_FILE_ANSI: &str = "tn-columns-ansi.txt";

/// Сколько последних строк командной строки помним.
const COMMAND_HISTORY_LIMIT: usize = 20;

/// Пресеты быстрого фильтра из меню «Вид».
const FILTER_PROGRAMS: &str = "*.sh;*.bin;*.exe;*.AppImage;*.run;*.py;*.pl";
const FILTER_IMAGES: &str = "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp;*.svg;*.ico";

/// Что должно случиться после ответа «Сохранить» в вопросе о правке: закрыть окно или открыть
/// отложенный файл. Отдельный тип нужен потому, что «закрыть» и «ничего не отложено» — не одно и то
/// же: пока ответ «Сохранить» тянет за собой второй вопрос (внешняя правка, смешанные концы строк),
/// намерение обязано помниться, иначе закрытие и открытие терялись (аудит 03.12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorIntent {
    Close,
    /// Прямой legacy-вызов, который ждёт завершения чтения.
    Open(std::path::PathBuf),
    /// Открытие из F4/UI: чтение выполняется в `Jobs`.
    OpenBackground(std::path::PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingEditorOpen {
    pub job_id: u64,
    pub request_id: u64,
    pub path: PathBuf,
    pub previous_editor: Option<(PathBuf, u64)>,
    pub editor_generation: u64,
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

/// Состояние быстрого просмотра (`Ctrl+Q`). `requested` — файл, уже заказанный в очередь:
/// без него окно заказывало бы одно и то же на каждом кадре, пока курсор стоит на месте.
#[derive(Clone, Debug, Default)]
pub struct QuickState {
    pub on: bool,
    pub requested: Option<PathBuf>,
    pub view: Option<tn_fs::quick::QuickView>,
    /// Почему не показали: файл не прочитался.
    pub error: Option<String>,
}

/// Как писать путь в тексте для буфера: имя, полный путь или UNC-путь.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    Names,
    Paths,
    Unc,
}

/// Материал формы массового переименования: что переименовываем и что занято.
#[derive(Clone, Debug, Default)]
struct MassRenameInput {
    sources: Vec<tn_fs::massrename::RenameSource>,
    /// Идентичность показанных записей; план не даёт права переименовывать подмены.
    snapshots: Vec<tn_fs::ops::Snapshot>,
    /// Имена соседей как есть, включая сами выбранные элементы: складывает уже план.
    existing: std::collections::HashSet<std::ffi::OsString>,
    /// Чувствительность регистра каталога по API места назначения:
    /// снята один раз при открытии формы; preview и применение используют её же.
    sensitivity: tn_fs::massrename::CaseSensitivity,
}

/// Короткий отчёт об операции для `state` и протокола.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastOp {
    pub kind: &'static str,
    pub report: OpReport,
}

/// Что произошло от команды: молча «ничего не произошло» хуже, поэтому каждый
/// исход назван отдельно (работа в очереди, вопрос человеку, отказ с кодом).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Quit,
    /// Работа принята в очередь: номер задачи виден в `state.jobs` и `status`.
    Queued(u64),
    /// Открыт диалог: работа ждёт ответа, а не завершилась.
    Question(String),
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
    /// Снимки исходников на момент копирования/вырезания, а не на момент вставки.
    clipboard_confirmed: Option<Vec<tn_fs::Confirmed>>,
    /// Системный буфер обмена: шов `SystemClipboard`. По умолчанию — отказ
    /// (`NullClipboard`), окно подставляет настоящий, тест — `MemoryClipboard`.
    system_clipboard: Box<dyn SystemClipboard>,
    /// Последний текст, ушедший в системный буфер: для `state` и для тестов.
    last_clipboard: Option<String>,
    /// Кого касается открытое окно свойств: все отмеченные или файл под курсором. В
    /// `Dialog::context` один путь (язык протокола), а писать надо в каждый — список целей здесь.
    properties_targets: Vec<PathBuf>,
    /// Снимки объектов, показанных в открытом окне; не обновляются по пути перед записью.
    properties_snapshots: Vec<tn_fs::ops::Snapshot>,
    /// Каким терминалом открыли окно (имя программы) — для `state`.
    terminal_program: Option<String>,
    /// Быстрый просмотр (`Ctrl+Q`): включён, для какого файла и что показать.
    quick: QuickState,
    /// Кэш эскизов: миниатюры, посчитанные потоком задач.
    thumbs: ThumbCache,
    /// Свободное место по пути панели: путь → `(когда ответили, байты)`.
    /// `None` внутри — «спросили, ответа нет» (нет прав, том не отвечает):
    /// ноль вместо «не знаю» не подставляется, иначе он читался бы как «места нет».
    free_cache: HashMap<PathBuf, (Instant, Option<u64>)>,
    /// Путь панели → когда спрашивали последний раз: пока ответа нет, повторный
    /// вопрос не чаще `FREE_EVERY`, иначе кадр завалил бы поток запросами.
    free_asked: HashMap<PathBuf, Instant>,
    /// Поток, который спрашивает систему: `df` на сетевом томе висит секундами,
    /// а кадр ждать не обязан (I24 — тяжёлое не в потоке интерфейса).
    free_probe: Option<FreeSpaceProbe>,
    /// Что уже заказано (ждём ответа) и что не получилось — чтобы не заказывать
    /// один и тот же файл на каждом кадре.
    thumbs_pending: std::collections::HashSet<PathBuf>,
    thumbs_failed: HashMap<PathBuf, String>,
    menu: Option<MenuState>,
    palette: Option<PaletteState>,
    /// Открытые диалоги: активный — последний. Пока живёт прежняя
    /// семантика «открытие поверх — замена», стек глубже одного не бывает;
    /// окна инструментов (шаг 3) смогут держать несколько.
    dialogs: Vec<DialogSlot>,
    next_dialog_id: u64,
    /// Экран настройки клавиш (`KEYS.md` §8): открыт — значит клавиши идут ему.
    keys: Option<KeySettings>,
    pending_op: Option<PendingOp>,
    pending_rest: Option<PendingRest>,
    /// Итоги задач, которым нужен диалог, но диалог уже открыт. Показываются по одному после
    /// ответа: прежде новый вопрос молча заменял открытый вместе с его `pending_op`, и человек
    /// терял вопрос, на который собирался ответить.
    held_results: std::collections::VecDeque<crate::jobs::Finished>,
    /// Очередь задач: операции идут в своём потоке (M6, I12).
    jobs: Jobs,
    /// Чтение каталогов идёт вне потока интерфейса (I24), поколения — на панель (I3).
    scans: ScanPool,
    scan_epoch: [u64; 2],
    /// Токены активных обходов: устаревший branch scan прекращается, а не только отбрасывается.
    scan_cancel: [tn_fs::CancelToken; 2],
    /// Запросы, ответ на которые ещё не пришёл: чей, куда и под каким поколением.
    pending_scans: Vec<PendingScan>,
    /// Партии чтения, ещё не показанные панели: копятся до конца кадра.
    /// Каждая партия — пересборка списка (фильтр, сортировка, клон всех строк): на каждую из
    /// пятисот партий это пятнадцать секунд на каталоге в 100 000 файлов, раз в кадр — доли
    /// секунды, а человек всё равно увидит не больше, чем влезает на экран.
    staged_entries: [Vec<tn_core::entry::FileEntry>; 2],
    /// Путь, на котором стоял курсор до чтения: `append_entries` возвращает его,
    /// а отложенная партия применяется позже — значит, и путь нужен позже.
    staged_cursor: [Option<PathBuf>; 2],
    /// Готовые ответы, которые ждёт синхронный вызов `load`: (поколение, итог).
    finished_scans: Vec<(u64, Result<(), FsError>)>,
    /// Где лежат привязки клавиш. Путь известен всегда, файл может не существовать:
    /// тогда действуют умолчания.
    keys_path: PathBuf,
    /// Что случилось при последнем сохранении настроек: молчаливая потеря прав
    /// на файл выглядела бы как «клавиши сами сбросились».
    keys_note: Option<String>,
    /// Варианты темы, которые отдаёт семейный кит: `(id, подпись)` — список
    /// для подменю «Тема». Пуст, пока приложение его не передало (протокол
    /// тему не рисует, но выбор запомнит и применит окно при старте).
    theme_options: Vec<(String, String)>,
    /// Выбранная тема по id кита (`light`/`dark`/`system`); умолчание — `system`.
    theme_id: String,
    /// Где лежит выбор темы: файл может отсутствовать — тогда умолчание.
    theme_path: PathBuf,
    /// Что случилось с чтением/записью выбора темы — видно в `state.theme`.
    theme_note: Option<String>,
    /// Итог последней законченной задачи. Хранится отдельно от возврата `drain_jobs`,
    /// потому что очередь подтягивает и отрисовка: без этого `status` между `copy`
    /// и `wait` съедал бы ответ на операцию.
    last_job: Option<Outcome>,
    /// Журнал отмены: что можно вернуть назад, от свежего к старому.
    /// Хранится **в памяти сессии** и только по отчётам операций: отмена обещает ровно то, что
    /// операция записала в отчёте; глубина — десять шагов.
    /// Открытый просмотр (`F3`) и `Enter` на файле: пока он открыт, стрелки
    /// листают файл, а не список (`INVARIANTS.md` I20).
    viewer: Option<Viewer>,
    /// Готовое содержимое последнего просмотра: ключ (путь, длина, время) и данные.
    /// Живёт дольше окна — в этом весь смысл: `F3`, `Esc`, `F3` не читает дважды.
    preview_cache: tn_core::preview::PreviewCache<ViewerData>,
    /// Открытый редактор (`F4`): он забирает ввод целиком, как диалог.
    editor: Option<Editor>,
    /// Материал формы массового переименования: элементы и имена соседей.
    /// Снимок берётся при открытии: превью пересчитывается по нему и не читает
    /// диск из отрисовки — то же правило, что у панели.
    mass_rename: Option<MassRenameInput>,
    /// Запись, для которой открыта форма одиночного переименования.
    rename_target: Option<tn_fs::ops::Snapshot>,
    /// Исходник, показанный в форме разбиения.
    split_target: Option<tn_fs::ops::Snapshot>,
    /// Часть, для которой открыт вопрос о сборке (`JoinFiles`).
    join_target: Option<tn_fs::ops::Snapshot>,
    /// Элемент, для которого открыт вопрос о создании ярлыка (`Shortcut`).
    shortcut_target: Option<tn_fs::ops::Snapshot>,
    /// Записи корзины, для которых открыт вопрос о возврате (`TrashRestore`).
    pending_trash_restore: Option<Vec<tn_fs::trashcan::RestoreTarget>>,
    /// Начало прерванной конфликтом операции: её отчёт ещё не полон, но план
    /// отмены уже копится, чтобы отмена не потеряла первую половину.
    /// Операция, которую отменить нельзя, и причина — чтобы `Ctrl+Z` не молчал.
    /// Сколько строк панели видно на экране — свойство **окна**, а не модели:
    /// протокол показывает 12 строк (`RENDER_WINDOW`), живое окно — сколько влезло.
    /// По этому числу принимаются все решения о прокрутке (колесо, `PgUp`, «курсор виден»).
    window_rows: usize,
    /// Сколько строк текста вмещает каждое окно (`F3`, `F4`) — **по окну**, а не
    /// одно на два: окна разной высоты не должны перебивать друг другу прокрутку.
    /// `None` — окно ещё не сказало, действует текстовый экран (`window_rows - 1`).
    text_rows: [Option<usize>; 2],
    /// Ширина окна текста в знаках: у просмотра и правки своя, как и высота.
    /// `None` — окно ещё не сказало, действует `DEFAULT_TEXT_COLS`.
    text_cols: [Option<usize>; 2],
    /// Кегль текста в окнах `F3`/`F4`, в процентах, и перенос строк: одно число на оба окна, как
    /// `BAR_HEIGHT`, иначе шапки окон «дышали» бы по-разному. Живёт в модели, а не в окне (I16):
    /// зум, известный только окну, `state` не видит, и агент не может ни прочитать его, ни задать.
    text_zoom: u16,
    text_wrap: bool,
    /// Бумага окон `F3`/`F4`: фон, независимый от темы ОС. Одно состояние на оба
    /// окна — как кегль и перенос: окно своих флагов не держит.
    text_paper: tn_core::textwin::TextPaper,
    /// Режим чтения: узкая колонка, воздух, убранный хром. При включении перенос включается
    /// принудительно, а прежнее значение помнится здесь и возвращается на выходе.
    reading_mode: bool,
    reading_wrap_was: Option<bool>,
    /// Показ невидимых символов (`·`, `→`, `¶`) — одно состояние на оба окна, как перенос
    /// и кегль (`F4-19`; кнопка полосы — `F4-18`).
    text_specials: bool,
    /// Окно, которому принадлежит следующая клавиша: `viewer` или `editor`.
    /// Его ставят `view open`, `edit open` и `key @viewer …`, читает `state.text.focus`.
    text_focus: Option<tn_core::winmenu::WindowKind>,
    dialog_owner_hint: DialogOwner,
    /// Как тянется выделение мышью в текстовом окне: ставится нажатием, читается протяжкой
    /// (`1` клик — по знакам, `2` — по словам, `3` — по строкам). Одно поле на `F3` и `F4`:
    /// окно не помнит своих чисел, а протокол и окно тянут одинаково.
    text_granularity: tn_core::edit::Granularity,
    /// Какой раздел меню окна раскрыт: `[правка, просмотр]`, номера в списке
    /// разделов. Меню — такая же часть состояния, как кегль и перенос (I16).
    window_menu_open: [usize; 2],
    /// Выпадающее меню окна (`F3`/`F4`) раскрыто: клик по названию раздела, `F10`, `view menu open N`.
    /// Полоса меню в текстовом экране видна всегда, а раскрывашка — состояние модели, поэтому клик
    /// в окне и команда протокола — одно и то же (I16). `Esc`, `F10` и выбор пункта сворачивают его.
    window_menu_shown: [bool; 2],
    /// Клавиатурный курсор в раскрытом меню — номер строки раздела; `None` — курсора нет.
    window_menu_item: [Option<usize>; 2],
    /// Дочитывать хвост растущего файла в просмотре (`tail -f`). Живёт в модели, а не в окне:
    /// протокол обязан видеть режим и менять его, иначе окно знало бы то, чего не знает `state`.
    viewer_follow: bool,
    /// Оглавление показано левой колонкой. Флаг — модели: окно рисует колонку
    /// только по нему, а `state` говорит то же самое протоколу. Список заголовков один и тот же
    /// (`viewer_outline`), второй арифметики нет.
    viewer_outline_column: bool,
    /// Кодировка просмотра, выбранная человеком (меню «Кодировка», `view encoding`): держится, пока
    /// её не сменить или не выбрать авто, — как кодовая страница в Lister. `None` — автоопределение
    /// при каждом чтении. Живёт в модели: окно и протокол видят одно и то же.
    viewer_encoding: Option<tn_fs::TextEncoding>,
    /// Просмотренные файлы, последний — первым: список «Переключить файл» (`F2`). Живёт в модели,
    /// чтобы окно, меню и протокол видели один список.
    view_history: Vec<PathBuf>,
    /// Посчитанные размеры каталогов: `space` на каталоге кладёт сюда сумму.
    /// Живёт до перечитывания каталога — размер мог измениться.
    measured: HashMap<PathBuf, u64>,
    /// Каталоги, чей размер посчитан не целиком: отменили или часть дерева не читается
    /// Число в `measured` при этом есть, но выдавать его за итог нельзя —
    /// эта пометка и есть разница между «посчитано» и «посчитано, сколько успели».
    measured_partial: HashSet<PathBuf>,
    /// Что сейчас считается: пока задача идёт, статус говорит об этом словами.
    measuring: Option<PathBuf>,
    /// Вид, запомненный по папке (доктрина `ARCHITECTURE.md` §4a): только отличия
    /// от умолчания, чтобы папка продолжала следовать за изменением умолчания.
    views: HashMap<PathBuf, SortSpec>,
    /// Отпечаток каталога активной панели: по нему видно, что кто-то другой положил файл рядом
    /// (M7), не чаще раза в `WATCH_EVERY`. На диск смотрит только графика: у протокола каждый
    /// `screen` обязан быть повторяемым, а фоновая перезагрузка списка ломала бы скрипты.
    watch: Option<DirStamp>,
    /// Отпечаток снимает отдельный поток: `stat` каталога — это диск, а кадр не
    /// должен ждать диск (I24, B8). Здесь только просьба и готовый ответ.
    probe: WatchProbe,
    /// Просьба уже отправлена и ответа ещё нет: вторую не шлём, иначе очередь
    /// просьб росла бы быстрее, чем поток успевает отвечать.
    watch_in_flight: bool,
    /// Ветка на панель: плоский список файлов вложенных каталогов (`Ctrl+B`).
    branch: [bool; 2],
    /// Номер фонового скана отмеченной ветки; устаревший ответ не перезаписывает другую вкладку.
    branch_jobs: [Option<u64>; 2],
    /// Каталоги, которые не прочитались при обходе ветки (путь от корня и причина).
    /// Пусто — ветка прочитана целиком; счёт уходит в `state` и в строку подсказки.
    branch_failed: [Vec<(PathBuf, String)>; 2],
    /// Почему список панели неполон: чтение каталога упало **после** первой партии, и человек
    /// видит префикс каталога. `None` — чтение дошло до конца. Ошибка до первой
    /// партии по-прежнему приходит ожидающему как `Err`, а не сюда.
    scan_failed: [Option<String>; 2],
    /// «Сохранить выделение»: пути, которые вернёт «Восстановить выделение».
    saved_selection: Vec<PathBuf>,
    /// Журнал операций на диске: отчёт после падения. Не обещание отмены.
    journal: journal::Journal,
    /// Корень корзины: `None` — из окружения (`trashbin::Roots`). Тест и протокол подставляют
    /// свой, потому что прогон не имеет права выбрасывать файлы в настоящую корзину человека.
    trash_root: Option<PathBuf>,
    /// Ошибка записи в текущей сессии: отсутствие записи нельзя выдавать за чистый журнал.
    journal_warning: Option<String>,
    /// Связь «задача очереди → запись журнала»: итог закрывает намерение.
    journal_of_job: HashMap<u64, journal::Key>,
    /// Остатки, показанные в вопросе об удалении: ответ «да» удаляет ровно их.
    recovery_pending_parts: Vec<tn_fs::Confirmed>,
    /// Показанное в вопросе намерение, повторно сверяется перед скрытием.
    recovery_pending_dismiss: Option<(journal::Intent, String)>,
    /// Проверка копии после записи: опция, а не гарантия. `Off` — как было.
    verify: tn_fs::ops::VerifyMode,
    /// Последний отчёт об одинаковых файлах: группы, пропуски и цена чтения.
    dupes: Option<tn_fs::dupes::DupeReport>,
    /// Кэш свёрток в памяти сессии: `(путь, размер, слепок) → SHA-256`. На диск не пишется.
    dupe_cache: tn_fs::dupes::HashCache,
    /// Последний отчёт о суммах: его видно и в `state`, и в окне.
    last_checksums: Option<jobs::DigestReport>,
    /// Раскладка панелей: друг под друга, скрыть неактивную, одинаковые размеры.
    layout: LayoutState,
    /// «Синхронная смена каталогов в панелях».
    sync_dirs: bool,
    /// «Включить слежение за каталогами»: опрос отпечатков каталогов.
    watching: bool,
    watch_stamps: [Option<DirStamp>; 2],
    /// Избранные каталоги (`Ctrl+D`).
    favorites: Vec<PathBuf>,
    /// Что сделать с выбранной строкой списка, когда человек нажмёт `Ок`.
    pending_pick: Option<PickAction>,
    /// Поиск файлов: запрос, номер задачи и последний отчёт.
    search: SearchState,
    /// Панель, показывающая попадания поиска: на какой стороне и чем собрана.
    /// `None` — панель снова каталог. Список и каталог — разные вещи, и различие живёт здесь.
    search_panel: [Option<SearchPanel>; 2],
    /// Сохранённые запросы: вход поиска на диске, не результат.
    saved_queries: Vec<tn_fs::search::SavedQuery>,
    /// Файл запросов: путь известен всегда, файл может не существовать.
    queries_path: PathBuf,
    /// Почему файл запросов не прочитан: битый файл не роняет старт.
    queries_note: Option<String>,
    /// Что начнётся, когда человек назовёт запрос (сохранить новое имя или переименовать).
    query_edit: Option<QueryEdit>,
    /// Запрос, ждущий ответа «заменить запись с тем же именем?».
    pending_query_save: Option<tn_fs::search::SavedQuery>,
    /// «Использовать список исключений файловых имён».
    exclude_list: bool,
    /// Ветка только по выделенным каталогам (`Ctrl+Shift+B`).
    branch_selected: bool,
    /// Командная строка: текст, история ввода и последний вывод.
    command_line: String,
    command_history: Vec<String>,
    command_history_index: Option<usize>,
    command_output: Option<String>,
    last_watch: Instant,
    /// Что было в просмотре до справки: `Esc` в шпаргалке возвращает файл.
    /// Стек в один шаг — глубже справок у нас нет.
    help_back: Option<Box<Viewer>>,
    /// Когда в прошлый раз сравнивался отпечаток файла редактора.
    last_editor_watch: Instant,
    /// Файл, который ждёт ответа на вопрос «сохранить изменения?»: `F4` по
    /// грязному буферу спрашивает, а не заменяет правку молча (находка A).
    editor_intent: Option<EditorIntent>,
    /// F4-запрос, чей worker-ответ ещё может быть применён.
    pending_editor_open: Option<PendingEditorOpen>,
    next_editor_request_id: u64,
    editor_generation: u64,
    /// Окно замены в правке спрашивает **выражение**. Помнится между вызовами:
    /// режим переключают редко, и каждый раз искать его заново — работа на пустом месте.
    replace_regex_mode: bool,
    /// Последний снятый снимок каталога: имя и данные — чтобы «сравнить» сразу
    /// после съёмки не читал файл заново, а `state` мог показать, что снято.
    dirsnapshot_last: Option<jobs::DirSnapshotDone>,
    /// Последний отчёт сравнения со снимком: имя и группы. Живёт до следующего сравнения.
    dirsnapshot_diff: Option<(String, tn_fs::dirsnapshot::DiffReport)>,
    /// Вопрос об удалении несёт **элементы**, а не имена: снимки сняты в момент, когда человек
    /// Смотрел на панель, и ответ относится к ним (`FS-SAFETY.md` §3).
    pending_delete: Option<Vec<tn_fs::Confirmed>>,
    /// Выбранные пути для диалога передачи (`F5`/`F6`).
    pending_transfer: Option<Vec<PathBuf>>,
    /// Идёт или готово сравнение: staging до открытия списка сравнения.
    pending_compare: Option<PendingCompare>,
    /// Снимки буфера и режим «вырезать» для вопроса о вставке (`Ctrl+V`).
    pending_paste: Option<(Vec<tn_fs::Confirmed>, bool)>,
    /// Те же часы для просмотра: своя частота, свой файл.
    last_viewer_watch: Instant,
}

/// Расспрос о свободном месте своим потоком.
/// `df` на сетевом томе может не ответить секундами, а кадр окна ждать не обязан (I24).
/// Не общий пул задач: у вопроса нет ни отмены, ни прогресса — только «сколько осталось».
struct FreeSpaceProbe {
    ask: std::sync::mpsc::Sender<PathBuf>,
    answers: std::sync::mpsc::Receiver<(PathBuf, Option<u64>)>,
}

impl FreeSpaceProbe {
    /// Один поток на оболочку; он живёт, пока жива оболочка (канал закрывается —
    /// поток выходит из цикла). Ответ несёт путь вопроса: по нему оболочка
    /// кладёт байты в кэш. Спрашивают по самому пути через ближайшего существующего
    /// предка: `statvfs`/`GetDiskFreeSpaceExW` сами находят том, а приближённый корень
    /// из списка дисков мог указать на чужой.
    fn start() -> Self {
        let (ask, requests) = std::sync::mpsc::channel::<PathBuf>();
        let (answers_tx, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(path) = requests.recv() {
                let at = tn_fs::drives::existing_ancestor(&path);
                let bytes = tn_platform::disk::free_space(&at);
                if answers_tx.send((path, bytes)).is_err() {
                    break;
                }
            }
        });
        Self { ask, answers }
    }
}

impl Shell {

    /// Последняя операция — одно простое действие над одним файлом (ярлык, терминал,
    /// команда): отчёт здесь — только счётчик, сделанное видно по `kind`.
    fn note_simple_op(&mut self, kind: &'static str) {
        self.last_op = Some(LastOp {
            kind,
            report: OpReport {
                files: 1,
                ..OpReport::default()
            },
        });
    }
    /// Окно-владелец открытого модального диалога (`Main`, когда диалога нет).
    pub fn dialog_owner(&self) -> DialogOwner {
        self.dialogs
            .last()
            .map(|slot| slot.owner)
            .unwrap_or(DialogOwner::Main)
    }

    pub(crate) fn with_dialog_owner<R>(
        &mut self,
        owner: DialogOwner,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let prev = self.dialog_owner_hint;
        self.dialog_owner_hint = owner;
        let result = f(self);
        self.dialog_owner_hint = prev;
        result
    }

    /// Свой корень корзины: тест и протокол подставляют его, чтобы не трогать настоящую.
    pub fn set_trash_root(&mut self, dir: impl Into<PathBuf>) {
        self.trash_root = Some(dir.into());
    }

    /// Какая корзина используется: подставленная или из окружения.
    pub(crate) fn trash_roots(&self) -> Result<tn_fs::trashbin::Roots, FsError> {
        match &self.trash_root {
            Some(dir) => Ok(tn_fs::trashbin::Roots::at(dir.clone())),
            None => tn_fs::trashbin::Roots::from_env(),
        }
    }
}

/// Наименьшая ширина рамы: уже — и подпись свойства не влезает, и «уехавшую»
/// раскладку на такой ширине проверять нечего.
const FRAME_MIN_WIDTH: usize = 40;

/// Отступ строки таблицы внутри рамы: подпись сведения стоит с него, галочки — тоже.
const FRAME_ROW_INDENT: usize = 2;

/// Верхняя граница, нижняя граница или разделитель рамы: `┌───┐`, `├───┤`, `└───┘`.
fn frame_edge(left: char, right: char, width: usize) -> String {
    format!("{left}{}{right}\n", "─".repeat(width.saturating_sub(2)))
}

/// Строка внутри рамы: границы и по отступу с каждой стороны.
fn frame_text(text: &str, inner: usize) -> String {
    format!("│ {} │\n", fit(text, inner))
}

/// Ширина одной графемы в терминальных колонках: шире всего её знака
/// (ZWJ-последовательность из emoji терминал рисует одной картинкой в две
/// колонки, а сумма ширин дала бы больше).
fn grapheme_width(grapheme: &str) -> usize {
    use unicode_width::UnicodeWidthChar;
    grapheme
        .chars()
        .filter_map(|character| character.width())
        .max()
        .unwrap_or(0)
}

/// Отображаемая ширина текста в терминальных колонках: CJK и emoji — две,
/// combining-знаки — ноль (R16). Для чистого ASCII равна числу знаков.
fn display_width(text: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).map(grapheme_width).sum()
}

/// Влезть ровно в `width` колонок: короткое — добить пробелами, длинное —
/// порезать с `…`. Молча обрезанная строка выглядела бы полной, поэтому
/// обрезка всегда видна (`UI.md` §7). Режется по границам графем (R17).
fn fit(text: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let text_width = display_width(text);
    if text_width <= width {
        let mut out = text.to_string();
        out.push_str(&" ".repeat(width - text_width));
        return out;
    }
    let keep = width.saturating_sub(1);
    let mut used = 0usize;
    let mut out = String::new();
    for grapheme in text.graphemes(true) {
        let grapheme_width = grapheme_width(grapheme);
        if used + grapheme_width > keep {
            break;
        }
        used += grapheme_width;
        out.push_str(grapheme);
    }
    out.push('…');
    out
}

/// Прижать к правому краю: полоса кнопок стоит там, где её ищет рука (`UI.md` §8).
fn pad_start(text: &str, width: usize) -> String {
    let text_width = display_width(text);
    if text_width >= width {
        return fit(text, width);
    }
    format!("{}{text}", " ".repeat(width - text_width))
}

/// Длинный путь режется **с начала**: хвост важнее, по нему ищут файл (`UI.md` §7).
/// Срез — по границам графем: базовая буква не отрывается от combining-знака,
/// а emoji-последовательность не рвётся пополам (R17).
pub fn fit_path_tail(text: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if display_width(text) <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let graphemes: Vec<&str> = text.graphemes(true).collect();
    let mut used = 0usize;
    let mut start = graphemes.len();
    for (index, grapheme) in graphemes.iter().enumerate().rev() {
        let grapheme_width = grapheme_width(grapheme);
        if used + grapheme_width > keep {
            break;
        }
        used += grapheme_width;
        start = index;
    }
    let mut out = String::from("…");
    for grapheme in &graphemes[start..] {
        out.push_str(grapheme);
    }
    out
}

/// Шапка рамы: имя окна и активная панель. Путь живёт в теле — один раз, а не два.
fn frame_header(shell: &Shell, inner: usize) -> String {
    fit(&format!("Total Navigator · {}", shell.active.id()), inner)
}

/// Тело рамы для открытого диалога: заголовок, поле или форма, таблица, кнопки.
fn frame_dialog(dialog: &Dialog, inner: usize) -> Vec<String> {
    use tn_core::dialog::RowValue;
    let mut lines = Vec::new();
    lines.push(fit(&dialog.title, inner));
    for text in dialog.prompt.split('\n').filter(|text| !text.is_empty()) {
        lines.push(fit(text, inner));
    }
    if dialog.is_form() {
        let fields = dialog.fields();
        for (index, (label, value)) in dialog.field_labels().iter().zip(fields.iter()).enumerate() {
            let cursor = if index == dialog.active_field() {
                "_"
            } else {
                ""
            };
            lines.push(fit(&format!("{label}: {value}{cursor}"), inner));
        }
    } else if dialog.has_input() {
        lines.push(fit(&format!("{}_", dialog.text), inner));
    }
    if dialog.has_rows() {
        // Ширина колонки подписи — по самой длинной подписи сведения, а не по окну:
        // значения начинаются с одной позиции во всех строках (`UI.md` §2).
        let column = dialog
            .rows()
            .iter()
            .filter(|row| !row.is_check())
            .map(|row| row.label.chars().count())
            .max()
            .unwrap_or(0)
            .min(inner / 3);
        let mut group = None;
        for row in dialog.rows() {
            if group != Some(row.group) {
                group = Some(row.group);
                lines.push(fit(row.group.title(), inner));
            }
            match &row.value {
                // Галочка — и значение, и контрол: второй колонки с тем же
                // значением рядом нет (`UI.md` §5).
                RowValue::Check { value, .. } => lines.push(fit(
                    &format!(
                        "{:indent$}{} {}",
                        "",
                        value.glyph(),
                        row.label_with_letter(),
                        indent = FRAME_ROW_INDENT
                    ),
                    inner,
                )),
                // Дата — та же колонка значений, что у сведения: подпись добивается
                // до одной ширины, поэтому даты стоят одна под другой (`UI.md` §2).
                RowValue::Date { text, .. } => {
                    let head = format!(
                        "{:indent$}{:<width$}",
                        "",
                        fit(&format!("{}:", row.label), column + 1),
                        width = column + 2,
                        indent = FRAME_ROW_INDENT
                    );
                    let mark = if row.touched() { "  (изм.)" } else { "" };
                    lines.push(fit(&format!("{head}{text}{mark}"), inner));
                }
                RowValue::Text(value) => {
                    // Подпись с двоеточием добивается до одной ширины: значение
                    // начинается с одного столбца во всех строках (`UI.md` §2).
                    let head = format!(
                        "{:indent$}{:<width$}",
                        "",
                        fit(&format!("{}:", row.label), column + 1),
                        width = column + 2,
                        indent = FRAME_ROW_INDENT
                    );
                    let value = if row.id == "path" {
                        let room = inner.saturating_sub(head.chars().count());
                        fit_path_tail(value, room)
                    } else {
                        value.clone()
                    };
                    lines.push(fit(&format!("{head}{value}"), inner));
                }
            }
        }
    }
    if matches!(dialog.kind, tn_core::dialog::DialogKind::CompareTransfer) {
        for line in dialog.compare_lines() {
            let glyph = if !line.selectable {
                "    "
            } else if line.checked {
                "[x] "
            } else {
                "[ ] "
            };
            lines.push(fit(&format!("{glyph}{}", line.text), inner));
        }
    }
    // Полоса кнопок — последняя строка тела. Недоступная кнопка в круглых скобках:
    // в окне её тоже не нажать, и в тексте это видно, а не угадывается.
    let buttons: Vec<String> = dialog
        .choices
        .iter()
        .map(|choice| {
            let disabled = *choice == Choice::Apply && !dialog.dirty();
            if disabled {
                format!("( {} )", choice.title())
            } else {
                format!("[ {} ]", choice.title())
            }
        })
        .collect();
    lines.push(pad_start(&buttons.join(" "), inner));
    lines
}

/// Тело рамы не длиннее окна: середина выбрасывается с видимым `…`, голова и хвост
/// остаются. Хвост важнее головы — именно в нём полоса кнопок и последние строки
/// сведения (`путь`, `отмечен`), а «кнопок нет» и было багом.
fn clip_frame_body(lines: Vec<String>, rows: usize, inner: usize) -> Vec<String> {
    // Меньше четырёх строк на тело — уже не окно, а рамка: держим хотя бы голову и хвост.
    let rows = rows.max(4);
    if lines.len() <= rows {
        return lines;
    }
    let tail = (rows - 1) / 2;
    let head = rows - 1 - tail;
    let mut out: Vec<String> = lines.iter().take(head).cloned().collect();
    out.push(fit("…", inner));
    out.extend(lines.iter().skip(lines.len() - tail).cloned());
    out
}

/// Размер для подписи: `512 Б`, `12 Кб`, `3.4 Мб` — это `tn_core::units::size_text`, то же
/// правило, что у панели, быстрого просмотра и подвала окон. Своя копия говорила `1.5 KiB`
/// там, где рядом стояло `1.5 Мб`: один файл читался двумя числами, латиница уезжала в `state`.
fn human_size(bytes: u64) -> String {
    tn_core::units::size_text(bytes)
}

/// Что в разделе меню можно выбрать: разделители и заглушки плана пропускаются.
#[derive(Clone, Debug, PartialEq, Eq)]
/// Пункт меню: рабочий или запланированный. Различие нужно и выбору, и `menu_run`.
pub enum MenuItem {
    /// Пункт делает работу. Других в меню не выбирают: подписи плана помечены
    /// `✗` и остаются снаружи выбора (`menu::MenuEntry::Missing`).
    Command(Command),
    /// Родитель подменю «Тема ▸»: работу не делает, а раскрывает варианты
    /// наведением, стрелкой вправо или `Enter`.
    ThemeParent,
    /// Вариант темы из списка кита по его id: запуск ставит тему и закрывает меню.
    ThemeOption(String),
}

impl MenuItem {
    /// Команда, которую пункт означает; у темы команды нет — `None`.
    pub fn command(&self) -> Option<Command> {
        match self {
            MenuItem::Command(command) => Some(*command),
            MenuItem::ThemeParent | MenuItem::ThemeOption(_) => None,
        }
    }
}

fn dialog_kind_id(kind: DialogKind) -> &'static str {
    match kind {
        DialogKind::Name(NameAction::CreateDir) => "create-dir",
        DialogKind::Name(NameAction::CreateFile) => "create-file",
        DialogKind::Name(NameAction::Rename) => "rename",
        // Имя запроса — не имя файла: у `state.dialog.kind` своё слово.
        DialogKind::Name(NameAction::QuerySave) => "query-save",
        DialogKind::Name(NameAction::QueryRename) => "query-rename",
        DialogKind::Mask(MaskAction::Mark) => "mark-mask",
        DialogKind::Mask(MaskAction::Unmark) => "unmark-mask",
        DialogKind::Confirm(ConfirmAction::TrashDelete) => "confirm-delete",
        DialogKind::Confirm(ConfirmAction::PermanentDelete) => "confirm-delete-permanent",
        DialogKind::Confirm(ConfirmAction::EditorSave) => "confirm-editor-save",
        DialogKind::Confirm(ConfirmAction::EditorOverwrite) => "confirm-editor-overwrite",
        DialogKind::Confirm(ConfirmAction::EditorReload) => "confirm-editor-reload",
        DialogKind::Confirm(ConfirmAction::QueryReplace) => "confirm-query-replace",
        DialogKind::Confirm(ConfirmAction::LowSpace) => "confirm-low-space",
        DialogKind::Confirm(ConfirmAction::EditorMixedEol) => "confirm-editor-mixed-eol",
        DialogKind::Confirm(ConfirmAction::RecoveryClean) => "confirm-recovery-clean",
        DialogKind::Confirm(ConfirmAction::RecoveryDismiss) => "confirm-recovery-dismiss",
        DialogKind::Confirm(ConfirmAction::JoinFiles) => "confirm-join",
        DialogKind::Confirm(ConfirmAction::TrashRestore) => "confirm-trash-restore",
        DialogKind::Confirm(ConfirmAction::Paste) => "confirm-paste",
        DialogKind::Confirm(ConfirmAction::Shortcut) => "confirm-shortcut",
        DialogKind::Conflict => "conflict",
        DialogKind::Filter => "filter",
        DialogKind::Properties => "properties",
        DialogKind::ColorReplace => "color-replace",
        DialogKind::Report | DialogKind::EditorSaveWarning => "report",
        DialogKind::Split => "split",
        DialogKind::Pick => "pick",
        DialogKind::Path => "path",
        DialogKind::Search => "search",
        DialogKind::MassRename => "mass-rename",
        DialogKind::FindText => "find-text",
        DialogKind::GotoLine => "goto-line",
        DialogKind::SaveViewAs => "save-view-as",
        DialogKind::SaveEditorAs => "save-editor-as",
        DialogKind::OpenEditorPath => "open-editor-path",
        DialogKind::Outline => "outline",
        DialogKind::ReplaceText => "replace-text",
        DialogKind::Transfer { moving: false } => "transfer-copy",
        DialogKind::Transfer { moving: true } => "transfer-move",
        DialogKind::CompareTransfer => "compare-transfer",
    }
}

fn menu_items(section: usize) -> Vec<MenuItem> {
    let Some(section) = menu::SECTIONS.get(section) else {
        return Vec::new();
    };
    section
        .entries
        .iter()
        // Пункт с `✗` не выбирается вовсе: `Enter` до него не доходит, и
        // обещать «нажми — узнаешь» меню больше не может (I14).
        .filter_map(|entry| match entry {
            menu::MenuEntry::Item(command) => Some(MenuItem::Command(*command)),
            _ => None,
        })
        .collect()
}

/// Клавиша-цифра `1`…`9` (не `0`: нулевой строки нет).
fn is_digit_key(text: &str) -> bool {
    digit_of(text).is_some()
}

fn digit_of(text: &str) -> Option<usize> {
    match text {
        "1" => Some(1),
        "2" => Some(2),
        "3" => Some(3),
        "4" => Some(4),
        "5" => Some(5),
        "6" => Some(6),
        "7" => Some(7),
        "8" => Some(8),
        "9" => Some(9),
        _ => None,
    }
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

#[cfg(test)]
pub(crate) mod tests;
