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
pub mod thumbs;

use jobs::{Cancel, Jobs};
use scans::ScanPool;

use std::sync::Arc;

use tn_core::clipboard::{unc_text, NullClipboard, SystemClipboard};
use tn_core::command::Command;
use tn_core::entry::EntryKind;
use tn_core::dialog::{Choice, ConfirmAction, Dialog, DialogKind, MaskAction, NameAction};
use tn_core::key_settings::{KeyRow, KeySettings};
use tn_core::keys::{Chord, KeyMap};
use tn_core::menu;
use tn_core::pane::Pane;
use tn_core::sort::{SortKey, SortSpec};
use tn_fs::ops;
use tn_fs::search::{SearchQuery, SearchReport};
use tn_fs::thumb::Thumb;
use thumbs::{Stamp, ThumbCache};
use tn_fs::{CancelToken, DirStamp, FsError, OpReport};

// Рендеры не зависят от `tn-fs` напрямую: политики и режимы приходят через оболочку.
pub use tn_fs::ops::{ConflictPolicy, DeleteMode, UndoPlan, UndoReport};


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
const VIEW_LIMIT: u64 = 8 * 1024 * 1024;

/// Сколько байт редактор берёт в буфер. Больше — не редактор, а просмотр.
const EDIT_LIMIT: u64 = 8 * 1024 * 1024;

/// Файл крупнее этого проверяется не в момент нажатия, а на ближайшем кадре:
/// разбор мебибайта JSON на каждую букву сделал бы набор вязким.
const EDIT_CHECK_LIMIT: usize = 1024 * 1024;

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
        self.closed.push(self.tabs[self.active].location().to_path_buf());
        while self.closed.len() > REOPEN_DEPTH {
            self.closed.remove(0);
        }
        if self.active_lock() == 2 {
            // Частичная блокировка: вкладку не закрываем.
            return false;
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
}

/// Состояние поиска файлов (`Alt+F7`): запрос, номер задачи и последний отчёт.
///
/// Отчёт живёт дольше задачи: по нему открывается список попаданий, и в него
/// смотрит `state` протокола.
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    pub root: PathBuf,
    pub mask: String,
    pub content: String,
    pub subdirs: bool,
    /// Номер задачи в очереди, пока обход идёт.
    pub job: Option<u64>,
    /// Последний отчёт (переживает закрытие списка).
    pub report: Option<SearchReport>,
}

/// Раскладка панелей — состояние, а не настройка окна.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutState {
    /// `true` — панели друг под друга, `false` — рядом.
    pub stacked: bool,
    /// Скрыть неактивную панель: работает на одной панели, вторая не видна.
    pub hide_inactive: bool,
    /// Размеры панелей одинаковые (после ручного перетаскивания — `false`).
    pub equal: bool,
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

/// Состояние быстрого просмотра (`Ctrl+Q`).
///
/// `requested` — файл, который уже заказан в очередь: без него окно заказывало
/// бы одно и то же на каждом кадре, пока курсор стоит на месте.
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
    /// Имена соседей в нижнем регистре, включая сами выбранные элементы.
    existing: std::collections::HashSet<String>,
}

/// Строка просмотра: номер, текст и тон (лог/diff) — цвет выбирает вьюха.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerRow {
    /// Номер строки с номерами для текста, смещение для hex — как в файле.
    pub number: String,
    /// Что видно. Для `.md` маркеры уже скрыты, строки с номерами — как в файле.
    pub text: String,
    pub class: tn_core::highlight::LineClass,
    /// Куски разметки (жирный, курсив, код, ссылка). Пусто у обычного текста.
    pub runs: Vec<tn_core::markdown::Run>,
}

/// Открытый просмотр файла.
///
/// Модель — из первой версии: текст читает `tn_fs::read_text_file` (кодировка,
/// концы строк, предел), тон строк — `tn_core::highlight`, двоичный файл
/// показывается hex-дампом `tn_core::preview`, байты для него читает
/// `tn_fs::PagedFile`. Вьюха только рисует.
pub struct Viewer {
    path: PathBuf,
    lines: Vec<String>,
    classes: Vec<tn_core::highlight::LineClass>,
    /// Разбор `.md`: показ берёт из него готовую строку, исходник остаётся в `lines`.
    markup: Option<Vec<tn_core::markdown::MarkdownLine>>,
    /// Показывать исходник вместо разметки: переключатель «Разметка / Исходник».
    raw: bool,
    scroll: usize,
    bytes: u64,
    encoding: tn_fs::TextEncoding,
    line_ending: tn_fs::LineEnding,
    truncated: bool,
    binary: bool,
    /// Картинка: формат и размеры по сигнатуре (перенос `fm-fs/preview.rs`).
    image: Option<tn_fs::ImageInfo>,
    /// Двоичный файл: окно читается байтами, а не строками.
    paged: Option<tn_fs::PagedFile>,
    query: String,
    /// Совпадения поиска: номера строк с единицы.
    matches: Vec<usize>,
    /// Где мы внутри `matches`.
    current: Option<usize>,
    /// Метка файла на момент чтения: по ней видно правку снаружи.
    stamp: Option<tn_fs::FileStamp>,
    /// Файл изменили снаружи после чтения — окно показывает это, а не молчит.
    external_change: bool,
    /// Показывать ANSI-цвета. `false` — escape-последовательности вырезаны,
    /// текст читается как текст; `true` — строка отдаётся как есть, чтобы
    /// окно раскрасило её `parse_ansi`.
    ansi: bool,
    /// Человек трогал переключатель: автоопределение больше не вмешивается.
    ansi_touched: bool,
    /// В файле вообще есть ANSI-последовательности.
    has_ansi: bool,
}

impl Viewer {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn line_count(&self) -> usize {
        // Картинка — не текст и не hex: её строки — карточка формата. Считать
        // ей hex-строки по размеру файла значило бы показывать «1 из 65» там,
        // где строк нет вовсе.
        if self.image.is_some() {
            return self.lines.len().max(1);
        }
        if self.binary {
            tn_core::preview::hex_line_count(self.bytes)
        } else {
            self.lines.len()
        }
    }

    /// В просмотре картинка: окно рисует файл, протокол — карточку формата.
    pub fn is_image(&self) -> bool {
        self.image.is_some()
    }

    /// Формат и размеры картинки — то же, что видно в заголовке (`PNG 200×100`).
    pub fn image_info(&self) -> Option<&tn_fs::ImageInfo> {
        self.image.as_ref()
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn binary(&self) -> bool {
        self.binary
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }


    pub fn encoding(&self) -> tn_fs::TextEncoding {
        self.encoding
    }

    pub fn line_ending(&self) -> tn_fs::LineEnding {
        self.line_ending
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Показывать ANSI-цвета (первая версия: `Ctrl+Shift+A` в просмотре).
    pub fn ansi(&self) -> bool {
        self.ansi
    }

    /// В файле есть ANSI-последовательности: окно рисует кнопку только тогда.
    pub fn has_ansi(&self) -> bool {
        self.has_ansi
    }

    fn toggle_ansi(&mut self) {
        self.ansi = !self.ansi;
        self.ansi_touched = true;
    }

    fn set_ansi(&mut self, ansi: bool) {
        self.ansi = ansi;
        self.ansi_touched = true;
    }

    /// Есть ли у файла разметка: переключатель «Разметка / Исходник» живёт только тут.
    pub fn has_markup(&self) -> bool {
        self.markup.is_some()
    }

    /// Показывать исходник вместо красивого рендера Markdown.
    pub fn raw(&self) -> bool {
        self.raw
    }

    /// Исходный текст файла без разметки: строки как есть, разделённые `\n`.
    /// Это то, что читает `TextView::markdown` и отдаёт `view raw` в протоколе.
    pub fn raw_text(&self) -> String {
        self.lines.join("\n")
    }

    fn toggle_raw(&mut self) -> bool {
        if self.markup.is_none() {
            return false;
        }
        self.raw = !self.raw;
        true
    }

    fn set_raw(&mut self, raw: bool) -> bool {
        if self.markup.is_none() {
            return false;
        }
        self.raw = raw;
        true
    }

    /// Сколько совпадений нашлось и какое из них текущее (с единицы).
    pub fn matches(&self) -> usize {
        self.matches.len()
    }

    pub fn current_match(&self) -> Option<usize> {
        self.current.map(|index| index + 1)
    }

    /// Номер текущей найденной строки с единицы.
    pub fn hit(&self) -> Option<usize> {
        self.current.and_then(|index| self.matches.get(index).copied())
    }

    /// Видимые строки. Окно задаёт модель (`window_rows`), а не вьюха.
    pub fn rows(&self, visible: usize) -> Vec<ViewerRow> {
        let visible = visible.max(1);
        if self.image.is_some() {
            // Карточка: формат, размеры, размер файла и честная строка о том,
            // что содержимое показывается картинкой, а не дампом.
            let end = (self.scroll + visible).min(self.lines.len());
            return (self.scroll..end)
                .map(|index| ViewerRow {
                    number: String::new(),
                    text: self.lines[index].clone(),
                    class: tn_core::highlight::LineClass::Plain,
                    runs: Vec::new(),
                })
                .collect();
        }
        if self.binary {
            return self.hex_rows(visible);
        }
        if self.lines.is_empty() {
            return vec![ViewerRow {
                number: String::new(),
                text: "файл пуст".to_string(),
                class: tn_core::highlight::LineClass::Plain,
                runs: Vec::new(),
            }];
        }
        let end = (self.scroll + visible).min(self.lines.len());
        let mut rows: Vec<ViewerRow> = (self.scroll..end)
            .map(|index| {
                // `.md` показывается разметкой: маркеры скрыты, куски
                // (жирный, курсив, код, ссылка) раскладывает окно. Исходник
                // остаётся в `lines` — по нему идут поиск и номера строк, а
                // переключатель «Исходник» берёт его без разбора.
                let (text, runs) = match self.markup.as_ref().filter(|_| !self.raw) {
                    Some(markup) => markup
                        .get(index)
                        .map(tn_core::markdown::render)
                        .map_or((String::new(), Vec::new()), |line| (line.text, line.runs)),
                    None => (
                        if self.ansi {
                            self.lines[index].clone()
                        } else {
                            tn_core::highlight::strip_ansi(&self.lines[index])
                        },
                        Vec::new(),
                    ),
                };
                ViewerRow {
                    number: format!("{:>6}", index + 1),
                    text,
                    class: self.classes.get(index).copied().unwrap_or_default(),
                    runs,
                }
            })
            .collect();
        if self.truncated && end == self.lines.len() {
            rows.push(ViewerRow {
                number: String::new(),
                text: format!(
                    "… показано начало: файл {} байт — дальше не читали",
                    self.bytes
                ),
                class: tn_core::highlight::LineClass::Plain,
                runs: Vec::new(),
            });
        }
        rows
    }

    fn hex_rows(&self, visible: usize) -> Vec<ViewerRow> {
        let offset = (self.scroll as u64) * tn_core::preview::HEX_BYTES_PER_ROW as u64;
        let Some(paged) = self.paged.as_ref() else {
            return Vec::new();
        };
        let len = visible * tn_core::preview::HEX_BYTES_PER_ROW;
        let bytes = paged.read_bytes(offset, len).unwrap_or_default();
        tn_core::preview::format_hex_window(offset, &bytes)
            .into_iter()
            .map(|row| ViewerRow {
                number: String::new(),
                text: row.label(),
                class: tn_core::highlight::LineClass::Plain,
                runs: Vec::new(),
            })
            .collect()
    }

    /// Прокрутка с ограничением по длине: колесо не уезжает в пустоту.
    fn scroll_by(&mut self, delta: isize, visible: usize) {
        let visible = visible.max(1);
        let last = self.line_count().saturating_sub(visible);
        let next = (self.scroll as isize).saturating_add(delta);
        self.scroll = next.clamp(0, last as isize) as usize;
    }

    fn scroll_to(&mut self, line: usize, visible: usize) {
        // Найденная строка встаёт в середину окна: сверху и снизу остаётся
        // контекст, как в первой версии.
        let target = line.saturating_sub(1).saturating_sub(visible / 2);
        self.scroll = 0;
        self.scroll_by(target as isize, visible);
    }

    /// Ищет все совпадения и встаёт на первое. `None` — не нашлось.
    fn search(&mut self, query: &str) -> Option<usize> {
        let needle = query.to_lowercase();
        self.query = query.to_string();
        self.matches = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains(&needle))
            .map(|(index, _)| index + 1)
            .collect();
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        self.current = Some(0);
        let count = self.matches.len();
        Some(count)
    }

    /// Следующее/предыдущее совпадение — `n`/`N` в просмотре.
    fn step_match(&mut self, delta: isize, visible: usize) -> Option<usize> {
        let count = self.matches.len();
        if count == 0 {
            return None;
        }
        let index = self.current.unwrap_or(0) as isize + delta;
        let index = index.rem_euclid(count as isize) as usize;
        self.current = Some(index);
        let line = self.matches[index];
        self.scroll_to(line, visible);
        Some(line)
    }

    /// Следующая строка с ошибкой или предупреждением — `F8` в просмотре.
    fn step_problem(&mut self, delta: isize, visible: usize) -> Option<usize> {
        let from = self.scroll as isize + if delta > 0 { 0 } else { -1 };
        let mut index = from + delta;
        while index >= 0 && (index as usize) < self.classes.len() {
            match self.classes[index as usize] {
                tn_core::highlight::LineClass::Log(level) if level.is_problem() => {
                    let line = index as usize + 1;
                    self.scroll_to(line, visible);
                    return Some(line);
                }
                _ => index += delta,
            }
        }
        None
    }
}

/// Открытый редактор (`F4`).
///
/// Текст правит `tn_core::edit::Buffer`, файл читает и пишет `tn_fs::textfile`
/// (та же кодировка и те же концы строк, что были в файле, атомарная запись).
/// Окно и протокол видят одно состояние: строки, курсор, «изменён».
pub struct Editor {
    path: PathBuf,
    buffer: tn_core::edit::Buffer,
    encoding: tn_fs::TextEncoding,
    line_ending: tn_fs::LineEnding,
    /// Отпечаток файла на момент чтения: по нему видно, что файл изменили снаружи.
    stamp: tn_fs::FileStamp,
    scroll: usize,
    truncated: bool,
    /// Автопроверка JSON/TOML: состояние и признак «текст менялся после неё».
    check: tn_core::check::CheckStatus,
    check_pending: bool,
    /// HEX-цвета файла для палитры: цвет и сколько раз он встречается.
    colors: Vec<tn_core::color::HexColor>,
    /// Файл изменили снаружи после чтения: предупреждаем до `F2`, а не после.
    ///
    /// Перенос `FileWatcher` первой версии (`fm-fs/src/watcher.rs`) нашими
    /// средствами: там события `notify`, здесь отпечаток файла раз в `WATCH_EVERY`.
    /// Контракт тот же — «правку снаружи видно без перечитывания руками», — а
    /// новой зависимости и плавающих тестов не появляется.
    external_change: bool,
    /// Свёртка содержимого, с которым синхронизирован буфер: метки мало, правка
    /// того же размера в ту же секунду её не меняет.
    content_hash: u64,
    /// Байты файла как они лежали на диске: по ним кодировка меняется без
    /// повторного чтения. После первой правки освобождаются: буфер уже свой.
    bytes: Vec<u8>,
    /// Режим «только чтение»: `F2` и смена концов строк отказывают.
    readonly: bool,
    /// Метка, которую человек сознательно принял кнопкой «Игнорировать»:
    /// баннер внешней правки больше не повторяется, а `F2` всё равно спросит.
    ignored_stamp: Option<tn_fs::FileStamp>,
}

impl Editor {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn buffer(&self) -> &tn_core::edit::Buffer {
        &self.buffer
    }

    pub fn encoding(&self) -> tn_fs::TextEncoding {
        self.encoding
    }

    pub fn line_ending(&self) -> tn_fs::LineEnding {
        self.line_ending
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    pub fn cursor(&self) -> (usize, usize) {
        self.buffer.cursor()
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }


    /// Состояние автопроверки: `Unsupported`, «ошибок нет» или ошибка с местом.
    pub fn check(&self) -> &tn_core::check::CheckStatus {
        &self.check
    }

    /// Строка для шапки редактора: пусто, если формат не проверяется.
    pub fn check_label(&self) -> String {
        self.check.label()
    }

    /// Строка файла, на которой в gutter стоит маркер ошибки.
    pub fn error_line(&self) -> Option<usize> {
        self.check.error_line()
    }

    /// Сколько строк можно прокрутить: последняя строка остаётся на экране.
    fn max_scroll(&self, visible: usize) -> usize {
        self.buffer.line_count().saturating_sub(visible.max(1))
    }

    /// Видимые строки редактора: номер, текст, признак курсорной строки.
    pub fn rows(&self, visible: usize) -> Vec<ViewerRow> {
        let visible = visible.max(1);
        let top = self.scroll.min(self.max_scroll(visible));
        let end = (top + visible).min(self.buffer.line_count());
        (top..end)
            .map(|index| ViewerRow {
                number: format!("{:>6}", index + 1),
                text: self.buffer.line(index).unwrap_or("").to_string(),
                class: tn_core::highlight::classify(
                    self.buffer.line(index).unwrap_or(""),
                    false,
                ),
                runs: Vec::new(),
            })
            .collect()
    }

    /// Верх окна, который редактор показывает: он же нужен вьюхе для каретки.
    pub fn window_top(&self, visible: usize) -> usize {
        self.scroll.min(self.max_scroll(visible))
    }

    /// Колесо мыши двигает окно, а каретку оставляет на месте — как в первой
    /// версии. Любая клавиша вернёт окно к каретке (`follow_cursor`).
    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let max = self.max_scroll(visible) as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
    }

    /// Каретка всегда в поле зрения: окно подтягивается к ней, а не наоборот.
    fn follow_cursor(&mut self, visible: usize) {
        let visible = visible.max(1);
        let cursor_row = self.buffer.cursor().0;
        if cursor_row < self.scroll {
            self.scroll = cursor_row;
        } else if cursor_row >= self.scroll + visible {
            self.scroll = cursor_row + 1 - visible;
        }
        self.scroll = self.scroll.min(self.max_scroll(visible));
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
    /// Системный буфер обмена: шов `SystemClipboard`. По умолчанию — отказ
    /// (`NullClipboard`), окно подставляет настоящий, тест — `MemoryClipboard`.
    system_clipboard: Box<dyn SystemClipboard>,
    /// Последний текст, ушедший в системный буфер: для `state` и для тестов.
    last_clipboard: Option<String>,
    /// Каким терминалом открыли окно (имя программы) — для `state`.
    terminal_program: Option<String>,
    /// Быстрый просмотр (`Ctrl+Q`): включён, для какого файла и что показать.
    quick: QuickState,
    /// Кэш эскизов: миниатюры, посчитанные потоком задач.
    thumbs: ThumbCache,
    /// Что уже заказано (ждём ответа) и что не получилось — чтобы не заказывать
    /// один и тот же файл на каждом кадре.
    thumbs_pending: std::collections::HashSet<PathBuf>,
    thumbs_failed: HashMap<PathBuf, String>,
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
    /// Открытый редактор (`F4`): он забирает ввод целиком, как диалог.
    editor: Option<Editor>,
    /// Материал формы массового переименования: элементы и имена соседей.
    /// Снимок берётся при открытии: превью пересчитывается по нему и не читает
    /// диск из отрисовки — то же правило, что у панели.
    mass_rename: Option<MassRenameInput>,
    /// Начало прерванной конфликтом операции: её отчёт ещё не полон, но план
    /// отмены уже копится, чтобы отмена не потеряла первую половину.
    pending_undo: Option<UndoPlan>,
    queued_undo: Vec<(u64, UndoPlan)>,
    /// Операция, которую отменить нельзя, и причина — чтобы `Ctrl+Z` не молчал.
    undo_gap: Option<String>,
    /// Сколько строк панели видно на экране. Это свойство **окна**, а не
    /// модели: текстовый протокол показывает 12 строк (`RENDER_WINDOW`), живое
    /// окно — столько, сколько влезло. Все решения о прокрутке (колесо, `PgUp`,
    /// «курсор виден») принимаются по этому числу, иначе курсор уезжал бы за
    /// нижний край высокого окна: панель держала бы его в окне из 12 строк.
    window_rows: usize,
    /// Строк, видимых в отдельном окне `F3`/`F4`. `None` — текстовый экран:
    /// тогда действует `window_rows - 1`, как было до отдельных окон. Окно
    /// выставляет число по своей высоте и зуму, чтобы прокрутка не прятала
    /// конец файла за краем.
    viewer_rows: Option<usize>,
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
    /// Ветка на панель: плоский список файлов вложенных каталогов (`Ctrl+B`).
    branch: [bool; 2],
    /// «Сохранить выделение»: пути, которые вернёт «Восстановить выделение».
    saved_selection: Vec<PathBuf>,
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
    /// Когда в прошлый раз сравнивался отпечаток файла редактора.
    last_editor_watch: Instant,
    /// Те же часы для просмотра: своя частота, свой файл.
    last_viewer_watch: Instant,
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
            branch: [false; 2],
            saved_selection: Vec::new(),
            last_checksums: None,
            layout: LayoutState::default(),
            sync_dirs: false,
            watching: false,
            watch_stamps: [None, None],
            favorites: Vec::new(),
            pending_pick: None,
            search: SearchState::default(),
            exclude_list: false,
            branch_selected: false,
            command_line: String::new(),
            command_history: Vec::new(),
            command_history_index: None,
            command_output: None,
            left: TabbedPane::new(left),
            right: TabbedPane::new(right),
            active: Side::Left,
            map: KeyMap::default_map(),
            stats: Stats::default(),
            quit: false,
            last_op: None,
            clipboard: None,
            system_clipboard: Box::new(NullClipboard),
            last_clipboard: None,
            terminal_program: None,
            quick: QuickState::default(),
            thumbs: ThumbCache::new(thumbs::CACHE_CAPACITY),
            thumbs_pending: std::collections::HashSet::new(),
            thumbs_failed: HashMap::new(),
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
            queued_undo: Vec::new(),
            undo_gap: None,
            viewer: None,
            editor: None,
            mass_rename: None,
            window_rows: RENDER_WINDOW,
            viewer_rows: None,
            measured: HashMap::new(),
            measuring: None,
            watch: None,
            last_watch: Instant::now(),
            last_editor_watch: Instant::now(),
            last_viewer_watch: Instant::now(),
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
            cursor_before_scan: self.pane(side).cursor_path().map(Path::to_path_buf),
        });
        self.scans
            .request_mode(path.to_path_buf(), epoch, self.branch[side.index()]);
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
                        } else if moving {
                            pane.reset_location(answer.path.clone());
                        }
                        pane.set_sort(spec);
                        pane.set_entries_partial(batch.entries);
                        self.pending_scans[index].applied = true;
                    } else {
                        pane.append_entries(batch.entries);
                    }
                    if !moving {
                        let previous = self.pending_scans[index].cursor_before_scan.clone();
                        if let Some(path) = previous && self.pane(side).cursor() == 0 {
                            self.pane_mut(side).set_cursor_to_path(&path);
                        }
                    }
                    if batch.last { self.pane_mut(side).prune_missing_marks(); }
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
        // Режим эскизов: пока панель ждёт каталог, заказываем миниатюры того,
        // что видно. Это очередь задач, а не работа в этом потоке (I24).
        self.sync_thumbs();
        self.sync_quick();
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

    /// Сколько вкладок у панели: это видят и человек, и протокол.
    pub fn tabs_count(&self, side: Side) -> usize {
        self.tabs(side).tabs.len()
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
        // Полная блокировка вкладки: панель не двигается с места.
        if self.tabs(side).active_lock() == 1 {
            return Outcome::Error("locked-tab".to_string());
        }
        self.remember_view(side);
        match self.load(side, path, true) {
            Ok(()) => {
                self.stats.navigations += 1;
                // «Синхронная смена каталогов»: вторая панель идёт следом.
                // Себя же не трогаем — иначе бесконечный обмен.
                if self.sync_dirs {
                    let other = side.other();
                    if self.pane(other).location() != path {
                        let target = path.to_path_buf();
                        let _ = self.load(other, &target, false);
                    }
                }
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    /// Выход на уровень выше (`Backspace` / `Enter` на `..`): курсор остаётся на
    /// каталоге, из которого вышли, а не прыгает на первую строку `..`.
    fn leave_dir(&mut self, side: Side) -> Outcome {
        let leaving = self.pane(side).location().to_path_buf();
        let Some(parent) = parent_of(&leaving) else {
            return Outcome::Done;
        };
        let outcome = self.navigate(side, &parent);
        if matches!(outcome, Outcome::Done) {
            self.pane_mut(side).set_cursor_to_path(&leaving);
        }
        outcome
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
        // Редактор — самый верхний слой: он забирает и буквы, и `Esc`,
        // иначе набор уходил бы в панель под ним (I20).
        if self.editor.is_some()
            && let Some(outcome) = self.editor_press(text)
        {
            return outcome;
        }
        // Просмотр — следующий слой после диалогов и меню: `Esc` закрывает его,
        // а не снимает фильтр панели под ним (I20, порядок `Esc`).
        if self.viewer.is_some()
            && let Some(outcome) = self.press_in_viewer(text)
        {
            return outcome;
        }
        self.press_global(text)
    }

    fn press_in_dialog(&mut self, text: &str) -> Option<Outcome> {
        let has_input = self.dialog.as_ref().map(Dialog::has_input).unwrap_or(false);
        let is_form = self.dialog.as_ref().map(Dialog::is_form).unwrap_or(false);
        let is_pick = self
            .dialog
            .as_ref()
            .map(|dialog| matches!(dialog.kind, tn_core::dialog::DialogKind::Pick))
            .unwrap_or(false);
        match text {
            // Список выбора: стрелки ходят по строкам, а не по кнопкам.
            "up" if is_pick => Some(self.dialog_pick_step(-1)),
            "down" if is_pick => Some(self.dialog_pick_step(1)),
            // Цифра в списке (история `Alt+↓`, избранное, цепочки) — сразу
            // переход на эту строку, как в TC. Номер видно и в протоколе, и в окне.
            _ if is_pick && is_digit_key(text) => Some(self.dialog_pick_number(text)),
            "escape" => Some(self.dialog_cancel()),
            "enter" => Some(self.dialog_accept()),
            // У формы `Tab` идёт по полям правила, а не по кнопкам: кнопок две,
            // и добежавшая до них каретка «Ок» вместо «Заменить» — частая опечатка.
            "tab" if is_form => Some(self.dialog_step_field(1)),
            "shift-tab" | "up" if is_form => Some(self.dialog_step_field(-1)),
            "down" if is_form => Some(self.dialog_step_field(1)),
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

    /// Клавиши просмотра: поиск, переходы по совпадениям и ошибкам, закрытие.
    ///
    /// Всё остальное уходит дальше: `F3`/`F4`, `Tab` и команды панели работают
    /// как обычно — просмотр не запирает окно, он только занимает экран.
    fn press_in_viewer(&mut self, text: &str) -> Option<Outcome> {
        match text {
            "escape" | "esc" => Some(self.viewer_close()),
            "n" => Some(self.viewer_next_match(1)),
            "shift-n" => Some(self.viewer_next_match(-1)),
            "f8" => Some(self.viewer_next_problem(1)),
            "shift-f8" => Some(self.viewer_next_problem(-1)),
            "f5" => Some(self.viewer_reload()),
            "ctrl-shift-a" => Some(self.viewer_toggle_ansi()),
            _ => None,
        }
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
        self.ensure_visible_all();
        outcome
    }

    fn dispatch_command(&mut self, command: Command) -> Outcome {
        let side = self.active;
        // Открытый просмотр забирает навигацию: стрелки и страницы листают файл,
        // а курсор панели стоит там, где его оставили (I20).
        if self.editor.is_some() {
            let key = match command {
                Command::CursorUp => Some("up"),
                Command::CursorDown => Some("down"),
                Command::PageUp => Some("pageup"),
                Command::PageDown => Some("pagedown"),
                Command::CursorFirst => Some("home"),
                Command::CursorLast => Some("end"),
                _ => None,
            };
            if let Some(key) = key
                && let Some(outcome) = self.editor_press(key)
            {
                return outcome;
            }
        }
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
            // Сетка эскизов: стрелки идут по ячейкам, а не по строкам списка
            // (`tn_core::grid::step` — одна дверь для окна и протокола).
            Command::CursorUp => self.cursor_step(side, 0, -1),
            Command::CursorDown => self.cursor_step(side, 0, 1),
            Command::PageUp => self.cursor_page(side, -1),
            Command::PageDown => self.cursor_page(side, 1),
            Command::CursorFirst => {
                self.pane_mut(side).set_cursor(0);
                Outcome::Done
            }
            Command::CursorLast => {
                let last = self.pane(side).rows().len().saturating_sub(1);
                self.pane_mut(side).set_cursor(last);
                Outcome::Done
            }
            // В режиме списка горизонтальные стрелки курсор не двигают, в сетке —
            // двигают на ячейку: иначе в сетке нельзя было бы пройти вправо.
            Command::CursorLeft => self.cursor_step(side, -1, 0),
            Command::CursorRight => self.cursor_step(side, 1, 0),
            Command::Activate => {
                let Some(entry) = self.pane(side).cursor_entry().cloned() else {
                    return Outcome::Done;
                };
                match entry.kind() {
                    EntryKind::Parent => self.leave_dir(side),
                    EntryKind::Dir => self.navigate(side, entry.path()),
                    // `Enter` на файле — это `F3`, как в TC: просмотр, а не тишина.
                    EntryKind::File => self.open_view(),
                }
            }
            // Ветка — не каталог: первый `Backspace` из неё выходит, а не уезжает
            // в родительский каталог (иначе список прыгал бы в непонятное место).
            Command::BranchView => {
                self.branch[side.index()] = !self.branch[side.index()];
                let path = self.pane(side).location().to_path_buf();
                self.request_scan(side, &path, false, true);
                Outcome::Done
            }
            Command::Leave if self.branch[side.index()] => {
                self.branch[side.index()] = false;
                let path = self.pane(side).location().to_path_buf();
                self.request_scan(side, &path, false, true);
                Outcome::Done
            }
            Command::Leave => self.leave_dir(side),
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
            Command::OpenTabHere => self.open_tab_on(self.active),
            Command::OpenTabHereOther => self.open_tab_on(self.active.other()),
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
                // Меняются местами активные вкладки, а не панели целиком:
                // у каждой панели своя стопка вкладок, и «поменять панели»
                // в TC не переставляет историю соседней.
                std::mem::swap(self.left.active_mut(), self.right.active_mut());
                Outcome::Done
            }
            Command::SwapPanesAll => {
                std::mem::swap(&mut self.left, &mut self.right);
                Outcome::Done
            }
            Command::TargetEqualsSource => {
                let target = self.pane(self.active).location().to_path_buf();
                self.navigate(self.active.other(), &target)
            }
            Command::ReverseSort => {
                let mut spec = self.pane(side).sort();
                spec.ascending = !spec.ascending;
                self.pane_mut(side).set_sort(spec);
                self.remember_view(side);
                Outcome::Done
            }
            Command::OpenInLeft => self.open_cursor_dir_in(Side::Left),
            Command::OpenInRight => self.open_cursor_dir_in(Side::Right),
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
            Command::MarkSameName => {
                self.pane_mut(side).mark_same_name_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameName => {
                self.pane_mut(side).unmark_same_name_as_cursor();
                Outcome::Done
            }
            Command::MarkSameNameExt => {
                self.pane_mut(side).mark_same_name_and_extension_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameNameExt => {
                self.pane_mut(side).unmark_same_name_and_extension_as_cursor();
                Outcome::Done
            }
            Command::ViewBrief => {
                self.pane_mut(side).set_view(tn_core::pane::ViewMode::Brief);
                Outcome::Done
            }
            Command::ViewDetailed => {
                self.pane_mut(side).set_view(tn_core::pane::ViewMode::Detailed);
                Outcome::Done
            }
            Command::ActivateLeft => {
                self.activate_side(Side::Left);
                Outcome::Done
            }
            Command::ActivateRight => {
                self.activate_side(Side::Right);
                Outcome::Done
            }
            Command::PanelsStacked => {
                self.layout.stacked = !self.layout.stacked;
                Outcome::Done
            }
            Command::PanelsEqualSize => {
                self.layout.equal = true;
                Outcome::Done
            }
            Command::HideInactivePane => {
                self.layout.hide_inactive = !self.layout.hide_inactive;
                Outcome::Done
            }
            Command::SyncDirs => {
                self.sync_dirs = !self.sync_dirs;
                Outcome::Done
            }
            Command::WatchDirs => {
                self.watching = !self.watching;
                if self.watching {
                    for side in [Side::Left, Side::Right] {
                        let path = self.pane(side).location().to_path_buf();
                        self.watch_stamps[side.index()] = Some(DirStamp::take(&path));
                    }
                }
                Outcome::Done
            }
            Command::HistoryList => self.open_history(false),
            Command::HistoryListAll => self.open_history(true),
            Command::Favorites => self.open_favorites(),
            Command::DrivesLeft => self.open_drives(Side::Left),
            Command::DrivesRight => self.open_drives(Side::Right),
            Command::NextDrive => self.switch_drive(true),
            Command::PrevDrive => self.switch_drive(false),
            Command::EditPath => {
                let current = self.pane(side).location().display().to_string();
                self.dialog_open(Dialog::path(&current))
            }
            Command::NavChains => self.open_chains(),
            Command::LockTab => {
                self.tabs_mut(side).toggle_lock(false);
                Outcome::Done
            }
            Command::PartialLockTab => {
                self.tabs_mut(side).toggle_lock(true);
                Outcome::Done
            }
            Command::NewTabBackground => {
                let path = self.pane(side).location().to_path_buf();
                self.tabs_mut(side).open_background(path);
                Outcome::Done
            }
            Command::BranchSelected => {
                let show = !self.branch_selected;
                self.branch_selected = show;
                self.set_branch_selected(side, show)
            }
            Command::FilterAll => self.filter_preset(""),
            Command::FilterPrograms => self.filter_preset(FILTER_PROGRAMS),
            Command::FilterImages => self.filter_preset(FILTER_IMAGES),
            Command::FilterDialog => self.dialog_open(Dialog::filter(self.pane(side).filter())),
            Command::ExcludeList => {
                let show = !self.exclude_list;
                self.exclude_list = show;
                let masks: Vec<String> = if show {
                    EXCLUDE_MASKS.iter().map(|mask| mask.to_string()).collect()
                } else {
                    Vec::new()
                };
                self.left.active_mut().set_excludes(masks.clone());
                self.right.active_mut().set_excludes(masks);
                Outcome::Done
            }
            Command::DirSizesAll => self.enqueue_all_sizes(),
            Command::OpenUnderCursor => {
                let entry = self.pane(side).cursor_entry().cloned();
                match entry {
                    Some(entry) if entry.is_dir() => self.press("enter"),
                    Some(entry) => Outcome::Error(format!(
                        "not-an-archive: {}",
                        entry.display()
                    )),
                    None => Outcome::Error("empty-pane".to_string()),
                }
            }
            Command::CompareDirs => self.compare_directories(false, false),
            Command::CompareDirsRecursive => self.compare_directories(true, false),
            Command::CompareDirsHideSame => self.compare_directories(false, true),
            Command::SaveSelectionFile => self.save_selection_file(false),
            Command::SaveSelectionFileAnsi => self.save_selection_file(true),
            // Системный буфер (`Инструменты`, десять пунктов TC). Внутренний
            // буфер файловых операций не трогается — это разные вещи.
            Command::ClipboardNames => self.clipboard_text(TextKind::Names),
            Command::ClipboardNamesPaths => self.clipboard_text(TextKind::Paths),
            Command::ClipboardNamesUnc => self.clipboard_text(TextKind::Unc),
            Command::ClipboardSourcePath => self.clipboard_dir(true),
            Command::ClipboardTargetPath => self.clipboard_dir(false),
            Command::ColumnsSave => self.columns_save(false),
            Command::ColumnsSaveAnsi => self.columns_save(true),
            Command::ColumnsCopy => self.clipboard_columns(TextKind::Names),
            Command::ColumnsCopyPaths => self.clipboard_columns(TextKind::Paths),
            Command::ColumnsCopyUnc => self.clipboard_columns(TextKind::Unc),
            Command::OpenTerminalHere => self.open_terminal_here(),
            Command::ViewThumbnails => self.view_thumbnails(),
            Command::ThumbsRefresh => self.thumbs_refresh(),
            Command::QuickView => self.quick_toggle(),
            Command::LoadSelectionFile => self.load_selection_file(),
            Command::LoadSelectionClipboard => self.load_selection_from_clipboard(),
            Command::CommandLinePath => self.command_line_take_path(),
            Command::CommandLinePrev => self.command_line_step(-1),
            Command::CommandLineNext => self.command_line_step(1),
            Command::CommandLineClear => {
                self.command_line.clear();
                Outcome::Done
            }
            Command::CommandLineRun | Command::CommandLineConsole => self.command_line_exec(),
            Command::MarkSamePath => {
                self.pane_mut(side).mark_same_parent();
                Outcome::Done
            }
            Command::UnmarkSamePath => {
                self.pane_mut(side).unmark_same_parent();
                Outcome::Done
            }
            Command::FilterMarked => {
                let show = !self.pane(side).marked_only();
                self.pane_mut(side).set_marked_only(show);
                Outcome::Done
            }
            Command::MarkFiles => {
                self.pane_mut(side).mark_files();
                Outcome::Done
            }
            Command::UnmarkFiles => {
                self.pane_mut(side).unmark_files();
                Outcome::Done
            }
            Command::InvertFiles => {
                self.pane_mut(side).invert_files();
                Outcome::Done
            }
            Command::NextMarked => match self.pane_mut(side).next_marked() {
                Some(_) => Outcome::Done,
                None => Outcome::Error("nothing-marked".to_string()),
            },
            Command::PreviousMarked => match self.pane_mut(side).previous_marked() {
                Some(_) => Outcome::Done,
                None => Outcome::Error("nothing-marked".to_string()),
            },
            Command::SaveSelection => self.save_selection(),
            Command::RestoreSelection => self.restore_selection(),
            Command::CompareByContent => self.compare_by_content(),
            Command::ChecksumsCount => self.checksums_count(),
            Command::ChecksumsVerify => self.checksums_verify(),
            Command::SplitFile => self.ask_split(),
            Command::JoinFiles => self.join_parts_here(),
            Command::Attributes => self.ask_attributes(),
            Command::Shortcut => self.create_shortcut_here(),
            Command::MenuOpen => self.menu_open(),
            // Alt-мнемоники: раздел ищется по имени (`menu::SECTIONS`), поэтому
            // перестановка разделов не ломает клавиши.
            Command::MenuFiles => self.menu_open_section("files"),
            Command::MenuMark => self.menu_open_section("mark"),
            Command::MenuGo => self.menu_open_section("go"),
            Command::MenuShow => self.menu_open_section("show"),
            Command::MenuTabs => self.menu_open_section("tabs"),
            Command::MenuConfig => self.menu_open_section("tools"),
            Command::MenuTools => self.menu_open_section("tools_menu"),
            Command::MenuOwn => self.menu_open_section("own"),
            Command::MenuHelp => self.menu_open_section("help"),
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
            Command::ReloadViewer => self.viewer_reload(),
            Command::ToggleViewerAnsi => self.viewer_toggle_ansi(),
            Command::ToggleViewerRaw => self.viewer_toggle_raw(),
            Command::Edit => self.open_edit(),
            Command::ReloadEditor => self.editor_reload(),
            Command::OverwriteEditor => self.editor_overwrite(),
            Command::ToggleReadOnly => self.editor_toggle_read_only(),
            Command::ToggleLineEnding => self.editor_toggle_line_ending(),
            Command::IgnoreExternalChange => self.editor_ignore_external_change(),
            Command::Undo => self.undo(),
            Command::DirSize => self.dir_size(),
            Command::SearchFiles => self.search_open(),
            Command::MarkUpExtend => self.mark_extend(-1),
            Command::MarkDownExtend => self.mark_extend(1),
            Command::Properties => self.show_properties(),
            Command::MassRename => self.open_mass_rename(),
            Command::MarkMask => self.dialog_open(Dialog::mask(MaskAction::Mark)),
            Command::UnmarkMask => self.dialog_open(Dialog::mask(MaskAction::Unmark)),
            Command::Copy => self.copy_selection(ConflictPolicy::Ask),
            Command::Move => self.move_selection(ConflictPolicy::Ask),
            Command::ClearFilter => {
                let had_filter = !self.pane(side).filter().is_empty();
                self.pane_mut(side).set_filter(String::new());
                // `Esc`, которому больше нечего снимать, останавливает поиск —
                // так же прерывает обход Total Commander. Если фильтр был, первый
                // `Esc` занят им: порядок «сначала ближнее» (I20).
                if !had_filter && self.search.job.is_some() {
                    let _ = self.search_cancel();
                }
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
        }
    }

    /// После `Insert` курсор уходит на строку ниже, как в TC: иначе отметку не видно.
    ///
    /// Движение **не сбрасывает** якорь диапазона: связка `Insert` → `Shift+↓`
    /// должна отмечать от только что отмеченной строки, а не с нуля.
    fn advance_after_mark(&mut self, side: Side) {
        self.pane_mut(side).move_cursor_keep_anchor(1);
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

    /// Привести прокрутку обеих панелей в порядок.
    fn ensure_visible_all(&mut self) {
        let rows = self.window_rows;
        for side in [Side::Left, Side::Right] {
            self.pane_mut(side).ensure_visible(rows);
        }
    }

    /// Один шаг курсора в списке (`dx` в списке не двигает курсор — правило TC).
    fn cursor_step(&mut self, side: Side, _dx: isize, dy: isize) -> Outcome {
        if dy != 0 {
            self.pane_mut(side).move_cursor(dy);
        }
        Outcome::Done
    }

    fn cursor_page(&mut self, side: Side, direction: isize) -> Outcome {
        let page = self.window_rows as isize * direction;
        self.pane_mut(side).move_cursor(page);
        Outcome::Done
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

    /// `Ctrl+клик` по строке панели: переключить отметку без сдвига курсора вниз.
    pub fn click_mark(&mut self, side: Side, row: usize) -> Outcome {
        if row == 0 {
            return Outcome::Error("bad-row".to_string());
        }
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.pane_mut(side).toggle_mark_at_row(row - 1);
        Outcome::Done
    }

    /// `Shift+клик` по строке панели: отметить диапазон от якоря/курсора до строки.
    pub fn click_range(&mut self, side: Side, row: usize) -> Outcome {
        if row == 0 {
            return Outcome::Error("bad-row".to_string());
        }
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.pane_mut(side).extend_marks_to(row - 1);
        Outcome::Done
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
        // В редакторе колесо не двигает панель под ним: это был бы «скролл не туда».
        if self.editor.is_some() {
            return Outcome::Done;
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

    /// Открыть меню на разделе **по имени** (`files`, `mark`, …) — для Alt-мнемоник.
    ///
    /// Имя, а не номер: разделы переставлялись (round 53–56), а клавиши должны
    /// продолжать открывать то, что человек ждёт.
    pub fn menu_open_section(&mut self, id: &str) -> Outcome {
        match menu::SECTIONS.iter().position(|section| section.id == id) {
            Some(index) => self.menu_open_at(index),
            None => Outcome::Error(format!("no-section: {id}")),
        }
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

    /// Поставить выбор на пункт по номеру — так мышь ведёт подсветку в меню.
    ///
    /// Номер вне списка (или строка без пункта) выбора не трогает: мышь,
    /// проехавшая по разделителю, не должна ничего сбрасывать.
    pub fn menu_select(&mut self, item: usize) -> Outcome {
        let Some(state) = self.menu.as_mut() else {
            return Outcome::Error("menu-closed".to_string());
        };
        if item >= menu_items(state.section).len() {
            return Outcome::Done;
        }
        state.item = item;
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

    /// Сводка панели для нижней полосы: `0 Кб из 243 Кб, файлов: 0 из 5,
    /// папок: 0 из 4` (перенос из первой версии, `views/status_bar.rs`).
    pub fn pane_summary(&self, side: Side) -> String {
        self.pane(side).summary()
    }

    /// Включена ли ветка на панели (`Ctrl+B`).
    pub fn branch(&self, side: Side) -> bool {
        self.branch[side.index()]
    }

    pub fn bottom_bar(&self) -> Vec<String> {
        menu::bottom_bar(&self.map)
    }

    /// Подпись клавиши команды по эффективной карте (`KEYS.md` §1).
    /// Вьюха не пишет `Ctrl+Shift+M` строкой: переназначение обязано дойти до окна.
    pub fn shortcut_label(&self, command: Command) -> Option<String> {
        self.map.primary_label(command)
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

    // ---- Просмотр (F3) и правка (F4) -----------------------------------

    /// `Ctrl+M`: форма массового переименования.
    ///
    /// Модель — `tn_fs::massrename` (перенос из первой версии): правило, превью и
    /// проверка коллизий. Диалог только показывает то, что посчитала модель, и
    /// пересчитывает превью на каждый набор — в диск из отрисовки не ходим.
    ///
    /// Что попадает в форму: отмеченные элементы, а если не отмечено ничего —
    /// строка под курсором (`..` не переименовывается).
    pub fn open_mass_rename(&mut self) -> Outcome {
        let side = self.active;
        let pane = self.pane(side);
        let mut entries: Vec<tn_core::entry::FileEntry> = pane
            .marked()
            .into_iter()
            .filter(|entry| entry.kind() != EntryKind::Parent)
            .cloned()
            .collect();
        if entries.is_empty() {
            match pane.cursor_entry() {
                Some(entry) if entry.kind() != EntryKind::Parent => entries.push(entry.clone()),
                _ => return Outcome::Error("empty-pane".to_string()),
            }
        }
        let sources: Vec<tn_fs::massrename::RenameSource> = entries
            .iter()
            .map(|entry| tn_fs::massrename::RenameSource {
                path: entry.path().to_path_buf(),
                name: entry.display().to_string(),
                directory: entry.kind() == EntryKind::Dir,
            })
            .collect();
        let existing: std::collections::HashSet<String> = pane
            .rows()
            .iter()
            .map(|row| row.display().to_string().to_lowercase())
            .collect();
        let count = sources.len();
        self.mass_rename = Some(MassRenameInput { sources, existing });
        let outcome = self.dialog_open(Dialog::mass_rename(count));
        self.refresh_mass_rename();
        outcome
    }

    /// Пересчитать превью формы по её полям.
    ///
    /// Зовётся на каждый набор, `Tab` и открытие: между «набрал» и «увидел» нет
    /// ничего, что могло бы разойтись. Без полей и без материала формы ничего
    /// не делается — форма могла быть уже закрыта.
    fn refresh_mass_rename(&mut self) {
        let Some(input) = self.mass_rename.clone() else {
            return;
        };
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if !matches!(dialog.kind, DialogKind::MassRename) {
            return;
        }
        let fields = dialog.fields();
        let rule = rule_of(&fields);
        let plan = tn_fs::massrename::plan(&input.sources, &input.existing, &rule);
        dialog.set_prompt(mass_rename_text(&plan));
    }

    /// Выполнить план массового переименования: пары уже проверены моделью.
    ///
    /// Каждая пара идёт через `ops::rename_in_place`, то есть с проверкой имени и
    /// в журнал отмены. План с коллизией не выполняется вовсе: половина
    /// переименованных имён хуже, чем ни одного.
    fn apply_mass_rename(&mut self, fields: &[String]) -> Outcome {
        let Some(input) = self.mass_rename.take() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        let rule = rule_of(fields);
        let plan = tn_fs::massrename::plan(&input.sources, &input.existing, &rule);
        if plan.is_blocked() {
            return Outcome::Error("rename-blocked".to_string());
        }
        let mut report = OpReport::default();
        for (from, to) in plan.pairs() {
            let Some(name) = to.file_name().map(|name| name.to_string_lossy().to_string()) else {
                continue;
            };
            match ops::rename_in_place(&from, &name) {
                Ok(path) => {
                    report.files += 1;
                    report.moved.push((from, path));
                }
                Err(error) => {
                    // Первая же ошибка останавливает очередь: дальше имена уже не те,
                    // по которым строился план.
                    self.refresh_both();
                    return Outcome::Error(format!("{}: {error}", error.code()));
                }
            }
        }
        let outcome = report_outcome("mass-rename", &report, report.files);
        self.remember_op("mass-rename", report.clone());
        self.remember_undo("mass-rename", &report, false);
        self.refresh_both();
        outcome
    }

    // ---- Раскладка, синхронизация, слежение, списки ----------------------

    /// Сделать панель активной (`Левая панель` / `Правая панель`).
    pub fn activate_side(&mut self, side: Side) {
        self.active = side;
    }

    /// Раскладка панелей — для вида и протокола.
    pub fn layout(&self) -> LayoutState {
        self.layout
    }

    pub fn sync_dirs(&self) -> bool {
        self.sync_dirs
    }

    pub fn watching(&self) -> bool {
        self.watching
    }

    pub fn exclude_list(&self) -> bool {
        self.exclude_list
    }

    pub fn branch_selected(&self) -> bool {
        self.branch_selected
    }

    /// Опрос каталогов: если изменился отпечаток — панель перечитывается.
    ///
    /// Работает только при включённом слежении: без него никто не опрашивает
    /// диск, и это видно в `state` (`watching`).
    pub fn poll_dirs(&mut self) -> bool {
        if !self.watching {
            return false;
        }
        let mut reloaded = false;
        for side in [Side::Left, Side::Right] {
            let path = self.pane(side).location().to_path_buf();
            let changed = match self.watch_stamps[side.index()].as_ref() {
                Some(stamp) => stamp.changed(),
                None => true,
            };
            if changed {
                self.watch_stamps[side.index()] = Some(DirStamp::take(&path));
                let _ = self.load(side, &path, false);
                reloaded = true;
            }
        }
        reloaded
    }

    /// «История каталогов»: список путей панели, свежие сверху.
    ///
    /// Без прореживания (`Alt+Shift+↓`) список идёт в том же порядке, но с
    /// повторами: наша история и так не схлопывает одинаковые пути, поэтому
    /// отличие только в подписи — и это записано в `docs/KEYS.md`.
    pub fn open_history(&mut self, all: bool) -> Outcome {
        let items = self.history_items(all);
        if items.is_empty() {
            return Outcome::Error("history-empty".to_string());
        }
        let title = if all {
            "История каталогов (вся)"
        } else {
            "История каталогов"
        };
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick(title, items, None))
    }

    /// Строки меню истории: путь от свежего к старому. Текущий каталог помечен
    /// `*` — иначе непонятно, где человек стоит, а `Enter` на этой строке
    /// выглядит как «ничего не произошло».
    pub fn history_items(&self, all: bool) -> Vec<String> {
        let current = self.pane(self.active).location().to_path_buf();
        self.pane(self.active)
            .history_list(all)
            .into_iter()
            .map(|path| {
                let text = path.display().to_string();
                if path == current {
                    format!("* {text}")
                } else {
                    text
                }
            })
            .collect()
    }

    /// «Цепочки навигации»: предки текущего каталога от корня к нему.
    pub fn open_chains(&mut self) -> Outcome {
        let path = self.pane(self.active).location().to_path_buf();
        let mut items: Vec<String> = path
            .ancestors()
            .map(|ancestor| ancestor.display().to_string())
            .collect();
        items.reverse();
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick("Цепочки навигации", items, None))
    }

    /// Подписи дисков в том же порядке, что у меню `Alt+F1`.
    pub fn drive_labels(&self) -> Vec<String> {
        Self::drives()
            .iter()
            .map(|drive| tn_fs::drive_label(drive))
            .collect()
    }

    /// «Выбрать диск» (`Alt+F1`/`Alt+F2`): список дисков для названной панели.
    ///
    /// Диск текущей панели помечен `* ` — иначе список выглядит одинаково для
    /// обеих панелей, и непонятно, откуда человек уходит.
    pub fn open_drives(&mut self, side: Side) -> Outcome {
        let drives = Self::drives();
        let current = self.pane(side).location().to_path_buf();
        let here = tn_fs::root_of(&current, &drives);
        let items: Vec<String> = drives
            .iter()
            .enumerate()
            .map(|(index, drive)| {
                let label = tn_fs::drive_label(drive);
                if Some(index) == here {
                    format!("* {label}")
                } else {
                    label
                }
            })
            .collect();
        self.open_pick_for(side, "Выбор диска", items)
    }

    /// Список выбора, который уводит **названную** панель (`GoToSide`).
    ///
    /// Отдельный вход нужен и протоколу, и тестам: подставить свои строки
    /// дешевле, чем изображать настоящие диски.
    pub fn open_pick_for(&mut self, side: Side, title: &str, items: Vec<String>) -> Outcome {
        if items.is_empty() {
            return Outcome::Error("pick-empty".to_string());
        }
        self.pending_pick = Some(PickAction::GoToSide(side));
        self.dialog_open(Dialog::pick(title, items, None))
    }

    /// «Избранные каталоги»: первая строка — добавить текущий каталог.
    pub fn open_favorites(&mut self) -> Outcome {
        let mut items = vec!["＋ добавить текущий каталог".to_string()];
        items.extend(self.favorites.iter().map(|path| path.display().to_string()));
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick("Избранные каталоги", items, None))
    }

    /// Список избранного — для протокола и `state`.
    pub fn favorites(&self) -> &[PathBuf] {
        &self.favorites
    }

    /// Что делать с выбранной строкой списка.
    fn apply_pick(&mut self, dialog: &Dialog) -> Outcome {
        let Some(chosen) = dialog.picked().map(str::to_string) else {
            return Outcome::Error("pick-empty".to_string());
        };
        let action = self.pending_pick.take().unwrap_or(PickAction::GoTo);
        match action {
            PickAction::GoTo => {
                // Первая строка избранного — команда, а не путь.
                if chosen.starts_with('＋') {
                    let path = self.pane(self.active).location().to_path_buf();
                    if !self.favorites.contains(&path) {
                        self.favorites.push(path);
                    }
                    return Outcome::Done;
                }
                // Пометка `* ` — для глаз: в путь она не входит.
                let chosen = chosen.strip_prefix("* ").unwrap_or(chosen.as_str());
                self.navigate(self.active, &PathBuf::from(chosen))
            }
            PickAction::GoToSide(side) => {
                let chosen = chosen.strip_prefix("* ").unwrap_or(chosen.as_str());
                let path = PathBuf::from(chosen);
                // Диск — это каталог: если его нет, честно говорим, а не уходим
                // в пустоту (диск мог отключиться между списком и выбором).
                if !path.is_dir() {
                    return Outcome::Error(format!("no-drive: {}", path.display()));
                }
                self.navigate(side, &path)
            }
            PickAction::SearchHit => {
                // Строка списка — `путь` или `путь:12: текст`. Ищем попадание по
                // самой строке: путь может содержать `:`, поэтому не режем по нему.
                let path = self
                    .search_items()
                    .into_iter()
                    .find(|(item, _)| *item == chosen)
                    .map(|(_, path)| path);
                let Some(path) = path else {
                    return Outcome::Error("search-hit-unknown".to_string());
                };
                let dir = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.search.root.clone());
                let outcome = self.navigate(self.active, &dir);
                self.pane_mut(self.active).set_cursor_to_path(&path);
                outcome
            }
        }
    }

    /// Состояние поиска строкой: `найдено N · просмотрено M · …`.
    pub fn search_summary(&self) -> String {
        self.search
            .report
            .as_ref()
            .map(SearchReport::summary)
            .unwrap_or_default()
    }

    /// `Alt+F7`: форма поиска. Маска помнится с прошлого раза — как в TC.
    pub fn search_open(&mut self) -> Outcome {
        let root = self.pane(self.active).location().display().to_string();
        let mask = self.search.mask.clone();
        self.dialog_open(Dialog::search(&root, &mask))
    }

    /// Начать поиск: обход дерева уходит в очередь задач.
    ///
    /// Пустая маска означает «все файлы» (`*`): искать по содержимому, не зная
    /// имени, — обычное дело.
    pub fn search_start(&mut self, mask: &str, content: &str, subdirs: bool) -> Outcome {
        // Новый поиск заменяет прошлый список: висящий диалог закрывается, иначе
        // `wait` считал бы, что ответ уже пришёл, и отчёт не дошёл бы до `state`.
        self.dialog = None;
        self.pending_pick = None;
        let root = self.pane(self.active).location().to_path_buf();
        let mask = match mask.trim() {
            "" => "*".to_string(),
            other => other.to_string(),
        };
        let content = content.trim().to_string();
        let mut query = SearchQuery::new(root.clone(), &mask);
        if !subdirs {
            query = query.shallow();
        }
        if !content.is_empty() {
            query = query.with_content(&content);
        }
        let id = self.jobs.enqueue_search(query);
        self.search = SearchState {
            root,
            mask,
            content,
            subdirs,
            job: Some(id),
            report: None,
        };
        self.last_job = None;
        Outcome::Done
    }

    /// `Esc` во время поиска: остановить обход, панель не трогать.
    pub fn search_cancel(&mut self) -> Outcome {
        match self.search.job.take() {
            Some(id) => self.cancel_job(id),
            None => Outcome::Error("search-idle".to_string()),
        }
    }

    /// Закрыть список попаданий (`Esc` в списке). Сам поиск уже закончен.
    pub fn search_close(&mut self) -> Outcome {
        let results_open = self.pending_pick == Some(PickAction::SearchHit)
            && self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == tn_core::dialog::DialogKind::Pick);
        if results_open {
            self.pending_pick = None;
            self.dialog = None;
            Outcome::Done
        } else {
            Outcome::Error("no-search-results".to_string())
        }
    }

    /// Состояние поиска — для протокола и `state`.
    pub fn search_state(&self) -> &SearchState {
        &self.search
    }

    /// Список попаданий: строки отчёта и путь за каждой строкой.
    fn search_items(&self) -> Vec<(String, PathBuf)> {
        match &self.search.report {
            Some(report) => report
                .hits
                .iter()
                .map(|hit| (hit.line_text(), hit.path.clone()))
                .collect(),
            None => Vec::new(),
        }
    }

    /// Подписи для списка в избранном (первая строка всегда «добавить»).
    pub fn favorites_items(&self) -> Vec<String> {
        let mut items = vec!["＋ добавить текущий каталог".to_string()];
        items.extend(self.favorites.iter().map(|path| path.display().to_string()));
        items
    }

    /// Корни, по которым ходят «следующий/предыдущий диск»: точки монтирования.
    pub fn drives() -> Vec<PathBuf> {
        // Список и правило «какой диск у пути» живут в `tn-fs`: одни и те же
        // для меню, колеса дисков и подписи в протоколе.
        tn_fs::drives()
    }

    /// Перейти на следующий (`forward`) или предыдущий диск.
    pub fn switch_drive(&mut self, forward: bool) -> Outcome {
        let drives = Self::drives();
        let current = self.pane(self.active).location().to_path_buf();
        // Текущий диск — самый длинный корень, который является предком пути.
        let index = tn_fs::root_of(&current, &drives);
        let target = match index {
            Some(index) => {
                let count = drives.len();
                let next = if forward {
                    (index + 1) % count
                } else {
                    (index + count - 1) % count
                };
                drives[next].clone()
            }
            None => drives[0].clone(),
        };
        if target == current {
            return Outcome::Error("no-other-drive".to_string());
        }
        self.navigate(self.active, &target)
    }

    /// Пресет быстрого фильтра: пустая строка — снять фильтр.
    pub fn filter_preset(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_filter(mask.to_string());
        Outcome::Done
    }

    /// «Подсчитать размеры всех подкаталогов»: каждая папка — задача в очереди.
    pub fn enqueue_all_sizes(&mut self) -> Outcome {
        let side = self.active;
        let dirs: Vec<PathBuf> = self
            .pane(side)
            .rows()
            .iter()
            .filter(|entry| entry.is_dir())
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if dirs.is_empty() {
            return Outcome::Error("no-directories".to_string());
        }
        let mut first = None;
        for dir in dirs {
            let id = self.jobs.enqueue_measure(dir);
            first.get_or_insert(id);
        }
        match first {
            Some(id) => Outcome::Queued(id),
            None => Outcome::Error("no-directories".to_string()),
        }
    }

    /// Ветка по выделенному: показываются файлы отмеченных каталогов.
    ///
    /// Строки кладутся прямо в панель (`set_entries`), поэтому отдельный скан в
    /// фоне здесь не нужен: каталогов обычно единицы, и это действие человека,
    /// а не обход диска.
    pub fn set_branch_selected(&mut self, side: Side, on: bool) -> Outcome {
        if !on {
            self.branch[side.index()] = false;
            let path = self.pane(side).location().to_path_buf();
            self.request_scan(side, &path, false, true);
            return Outcome::Done;
        }
        let roots: Vec<PathBuf> = self
            .pane(side)
            .marked()
            .iter()
            .filter(|entry| entry.is_dir())
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if roots.is_empty() {
            self.branch_selected = false;
            return Outcome::Error("nothing-marked".to_string());
        }
        let mut files: Vec<tn_core::entry::FileEntry> = Vec::new();
        for root in roots {
            match tn_fs::scan_branch(&root) {
                Ok(entries) => files.extend(entries),
                Err(error) => return Outcome::Error(format!("{}: {error}", error.code())),
            }
        }
        if files.is_empty() {
            self.branch_selected = false;
            return Outcome::Error("branch-empty".to_string());
        }
        self.pane_mut(side).set_entries(files);
        self.branch[side.index()] = true;
        Outcome::Done
    }

    // ---- Сравнение каталогов, выделение в файл, командная строка ----------

    /// «Сравнить каталоги»: отчёт по двум панелям.
    ///
    /// Итог — то же окно отчёта, что у сумм: расхождение по байту, «только
    /// слева», «только справа», разный тип. Рекурсия и скрытие одинаковых —
    /// отдельные пункты меню, как в TC.
    pub fn compare_directories(&mut self, recursive: bool, hide_same: bool) -> Outcome {
        let left = self.pane(Side::Left).location().to_path_buf();
        let right = self.pane(Side::Right).location().to_path_buf();
        if left == right {
            return Outcome::Error("same-directory".to_string());
        }
        let rows = match tn_fs::compare_dirs(&left, &right, recursive, hide_same) {
            Ok(rows) => rows,
            Err(error) => return Outcome::Error(format!("{}: {error}", error.code())),
        };
        let differs = rows.iter().filter(|row| !row.same()).count();
        let mut body: Vec<String> = rows.iter().map(tn_fs::DirDiffRow::line).collect();
        if body.is_empty() {
            body.push("совпадений нет: каталоги пусты или одинаковы".to_string());
        }
        body.push(format!(
            "итого: {} строк, расхождений {differs}",
            rows.len()
        ));
        let title = if recursive {
            "Сравнить каталоги (с подкаталогами)"
        } else {
            "Сравнить каталоги"
        };
        self.dialog_open(Dialog::report(
            title,
            body.join("\n"),
            Some(format!("{} ↔ {}", left.display(), right.display())),
        ))
    }

    /// «Сохранить выделение в файл»: пути отмеченного, по одному в строке.
    ///
    /// `ansi` — концы строк `\r\n` и только ASCII: так файл читают старые
    /// редакторы Windows. Настоящей CP1251 у нас нет, поэтому не-ASCII буквы
    /// заменяются на `?` — это честнее, чем молча писать UTF-8 под именем ANSI.
    /// Миниатюра из кэша — только если отпечаток файла тот же.
    pub fn thumb_of(&self, path: &Path, stamp: Stamp) -> Option<Arc<Thumb>> {
        self.thumbs.get(path, stamp)
    }

    /// `Ctrl+Shift+F1`: «Просмотр эскизов» — режим вида панели.
    ///
    /// Повторное нажатие возвращает подробный вид: два состояния, как у
    /// `Ctrl+F1`/`Ctrl+F2`, а не третья дверь в никуда.
    pub fn view_thumbnails(&mut self) -> Outcome {
        let side = self.active;
        let view = if self.pane(side).view() == tn_core::pane::ViewMode::Thumbnails {
            tn_core::pane::ViewMode::Detailed
        } else {
            tn_core::pane::ViewMode::Thumbnails
        };
        self.pane_mut(side).set_view(view);
        if view == tn_core::pane::ViewMode::Thumbnails {
            self.sync_thumbs();
        }
        Outcome::Done
    }

    /// «Обновить выбранные эскизы»: забыть кэш отмеченных (или строки под
    /// курсором) и заказать миниатюры заново.
    pub fn thumbs_refresh(&mut self) -> Outcome {
        let entries = self.copy_entries();
        if entries.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        for entry in &entries {
            self.thumbs.forget(entry.path());
            self.thumbs_failed.remove(entry.path());
            self.thumbs_pending.remove(entry.path());
        }
        self.sync_thumbs();
        Outcome::Done
    }

    /// `Ctrl+Q`: включить или выключить быстрый просмотр.
    ///
    /// Включение сразу заказывает содержимое строки под курсором; выключение
    /// отпускает всё, чтобы память не держала прочитанное «на всякий случай».
    pub fn quick_toggle(&mut self) -> Outcome {
        if self.quick.on {
            self.quick = QuickState::default();
            return Outcome::Done;
        }
        self.quick = QuickState {
            on: true,
            ..QuickState::default()
        };
        self.sync_quick();
        Outcome::Done
    }

    /// Включить / выключить явно — для протокола (`quick on|off`).
    pub fn quick_set(&mut self, on: bool) -> Outcome {
        if on == self.quick.on {
            return Outcome::Done;
        }
        self.quick_toggle()
    }

    /// Держать быстрый просмотр в согласии с курсором.
    ///
    /// Курсор сдвинулся — заказываем новый файл; панель ушла из каталога —
    /// старое содержимое больше не про что, и оно уходит.
    pub fn sync_quick(&mut self) {
        if !self.quick.on {
            return;
        }
        let pane = self.pane(self.active);
        // Строка `..` — не файл: показывать её содержимое незачем.
        let on_parent = pane
            .rows()
            .get(pane.cursor())
            .is_none_or(|entry| entry.is_parent());
        if on_parent {
            self.quick.view = None;
            self.quick.requested = None;
            return;
        }
        let Some(path) = pane.cursor_path().map(Path::to_path_buf) else {
            self.quick.view = None;
            self.quick.requested = None;
            return;
        };
        if self.quick.requested.as_deref() == Some(path.as_path()) {
            return;
        }
        self.quick.requested = Some(path.clone());
        self.quick.error = None;
        self.jobs.enqueue_quick(path);
    }

    /// Что показывает быстрый просмотр — для протокола и вьюхи.
    pub fn quick_view(&self) -> Option<&tn_fs::quick::QuickView> {
        self.quick.view.as_ref()
    }

    pub fn quick_is_on(&self) -> bool {
        self.quick.on
    }

    /// Заказать миниатюры для того, что видно в режиме эскизов.
    ///
    /// Окно строк — `window_rows` от `scroll`: считать эскизы для тысячи файлов
    /// незачем, а видимые должны появиться сразу. Отпечаток берётся из строки
    /// панели, поэтому здесь нет ни одного файлового вызова (I24).
    pub fn sync_thumbs(&mut self) {
        /// Сколько миниатюр заказывать за раз: пачка маленькая, чтобы очередь
        /// не забивалась эскизами перед настоящими операциями.
        const BATCH: usize = 24;
        let window = self.window_rows.max(1);
        let mut wanted: Vec<jobs::ThumbRequest> = Vec::new();
        for side in [Side::Left, Side::Right] {
            if self.pane(side).view() != tn_core::pane::ViewMode::Thumbnails {
                continue;
            }
            let pane = self.pane(side);
            let start = pane.scroll().min(pane.rows().len());
            let end = (start + window).min(pane.rows().len());
            for entry in &pane.rows()[start..end] {
                if entry.is_dir() || entry.is_parent() {
                    continue;
                }
                if wanted.len() >= BATCH {
                    break;
                }
                let path = entry.path().to_path_buf();
                let stamp = Stamp::new(entry.size(), entry.modified());
                if self.thumbs.get(&path, stamp).is_some()
                    || self.thumbs_pending.contains(&path)
                    || self.thumbs_failed.contains_key(&path)
                {
                    continue;
                }
                wanted.push((path, entry.size(), entry.modified()));
            }
        }
        if wanted.is_empty() {
            return;
        }
        for (path, _, _) in &wanted {
            self.thumbs_pending.insert(path.clone());
        }
        self.jobs.enqueue_thumbs(wanted);
    }

    /// Сколько эскизов посчитано и сколько в работе — для `state`.
    pub fn thumbs_len(&self) -> usize {
        self.thumbs.len()
    }

    /// Подписи готовых миниатюр: путь и `PNG 640×480 → 96×72`.
    pub fn thumbs_labels(&self) -> Vec<(String, String)> {
        let side = self.active;
        let pane = self.pane(side);
        let mut out = Vec::new();
        for entry in pane.rows() {
            let stamp = Stamp::new(entry.size(), entry.modified());
            if let Some(thumb) = self.thumb_of(entry.path(), stamp) {
                out.push((entry.path().display().to_string(), thumb.label()));
            }
        }
        out
    }

    /// Почему эскиза нет: отказ виден в `state`, а не молчит.
    pub fn thumbs_failures(&self) -> Vec<(String, String)> {
        self.thumbs_failed
            .iter()
            .map(|(path, why)| (path.display().to_string(), why.clone()))
            .collect()
    }

    /// Строки для «копировать»: отмеченные, а если отметок нет — строка под
    /// курсором. Строка `..` не копируется никогда: это не файл.
    fn copy_entries(&self) -> Vec<tn_core::entry::FileEntry> {
        let pane = self.pane(self.active);
        let marked: Vec<tn_core::entry::FileEntry> = pane
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, _)| pane.is_marked_row(*index))
            .map(|(_, entry)| entry.clone())
            .collect();
        if !marked.is_empty() {
            return marked;
        }
        pane.rows()
            .get(pane.cursor())
            .filter(|entry| !entry.is_parent())
            .cloned()
            .into_iter()
            .collect()
    }

    /// Одно поле строки в том виде, который просили.
    fn entry_field(entry: &tn_core::entry::FileEntry, kind: TextKind) -> String {
        match kind {
            TextKind::Names => entry.display().to_string(),
            TextKind::Paths => entry.path().display().to_string(),
            TextKind::Unc => unc_text(entry.path()),
        }
    }

    /// Записать текст в системный буфер. `no-clipboard` — честный отказ без
    /// реализации (протокол, машина без графической сессии).
    fn system_write(&mut self, kind: &'static str, files: usize, text: String) -> Outcome {
        if text.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        match self.system_clipboard.set_text(&text) {
            Ok(()) => {
                self.last_clipboard = Some(text);
                self.last_op = Some(LastOp {
                    kind,
                    report: OpReport {
                        files,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(error),
        }
    }

    /// «Копировать имена файлов…»: строки через перевод строки, без хвостового.
    pub fn clipboard_text(&mut self, kind: TextKind) -> Outcome {
        let entries = self.copy_entries();
        let text = entries
            .iter()
            .map(|entry| Self::entry_field(entry, kind))
            .collect::<Vec<_>>()
            .join("\n");
        self.system_write("clipboard-names", entries.len(), text)
    }

    /// «Копировать в буфер путь источника / получателя».
    ///
    /// Получатель — каталог **второй** панели: именно туда пойдёт копирование.
    pub fn clipboard_dir(&mut self, source: bool) -> Outcome {
        let side = match source {
            true => self.active,
            false => self.active.other(),
        };
        let path = self.pane(side).location().to_path_buf();
        let text = path.display().to_string();
        self.system_write(
            if source {
                "clipboard-source-path"
            } else {
                "clipboard-target-path"
            },
            1,
            text,
        )
    }

    /// Строки «все колонки»: имя (или путь), размер, дата — через табуляцию.
    ///
    /// Колонки те же, что видит подробный вид панели: имя, размер, дата.
    fn columns_text(&self, entries: &[tn_core::entry::FileEntry], kind: TextKind) -> String {
        entries
            .iter()
            .map(|entry| {
                let name = Self::entry_field(entry, kind);
                let size = if entry.is_dir() {
                    "<dir>".to_string()
                } else {
                    human_size(entry.size())
                };
                let date = entry
                    .modified()
                    .map(format_time)
                    .unwrap_or_else(|| "-".to_string());
                format!("{name}\t{size}\t{date}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// «Копировать содержимое всех колонок…» — в системный буфер.
    pub fn clipboard_columns(&mut self, kind: TextKind) -> Outcome {
        let entries = self.copy_entries();
        let text = self.columns_text(&entries, kind);
        self.system_write("columns-copy", entries.len(), text)
    }

    /// «Сохранить содержимое всех колонок в файл». ANSI-вариант — `\r\n` и
    /// только ASCII: не-ASCII заменяется `?`, как в файле выделения.
    pub fn columns_save(&mut self, ansi: bool) -> Outcome {
        let entries = self.copy_entries();
        if entries.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let side = self.active;
        let location = self.pane(side).location().to_path_buf();
        let target = location.join(if ansi { COLUMNS_FILE_ANSI } else { COLUMNS_FILE });
        let mut text = String::new();
        for line in self.columns_text(&entries, TextKind::Names).split('\n') {
            let line = if ansi {
                line.chars()
                    .map(|ch| if ch.is_ascii() { ch } else { '?' })
                    .collect::<String>()
            } else {
                line.to_string()
            };
            text.push_str(&line);
            text.push_str(if ansi { "\r\n" } else { "\n" });
        }
        // Файл не затирается: контракт тот же, что у файла выделения.
        let saved = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(text.as_bytes())?;
                file.sync_all()
            });
        match saved {
            Ok(()) => {
                self.last_op = Some(LastOp {
                    kind: if ansi { "columns-save-ansi" } else { "columns-save" },
                    report: OpReport {
                        files: entries.len(),
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!(
                "{}: {error}",
                tn_fs::FsError::from_io(&error, &target).code()
            )),
        }
    }

    /// «Открыть терминал здесь»: pty не делаем — просим систему открыть её
    /// терминал в каталоге активной панели.
    pub fn open_terminal_here(&mut self) -> Outcome {
        let dir = self.pane(self.active).location().to_path_buf();
        match tn_platform::terminal::open_terminal(&dir) {
            Ok(program) => {
                self.last_op = Some(LastOp {
                    kind: "open-terminal",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                self.terminal_program = Some(program);
                Outcome::Done
            }
            Err(error) => Outcome::Error(error),
        }
    }

    /// Поставить системный буфер (окно — настоящий, тест — `MemoryClipboard`).
    pub fn with_clipboard(mut self, clipboard: Box<dyn SystemClipboard>) -> Self {
        self.system_clipboard = clipboard;
        self
    }

    /// Что ушло в системный буфер последним — для `state` и для тестов.
    pub fn last_clipboard(&self) -> Option<&str> {
        self.last_clipboard.as_deref()
    }

    pub fn save_selection_file(&mut self, ansi: bool) -> Outcome {
        let side = self.active;
        let paths = self.pane(side).mark_paths();
        if paths.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let target = self.pane(side).location().join(SELECTION_FILE);
        let mut text = String::new();
        for path in &paths {
            let mut line = path.display().to_string();
            if ansi {
                line = line
                    .chars()
                    .map(|ch| if ch.is_ascii() { ch } else { '?' })
                    .collect();
            }
            text.push_str(&line);
            text.push_str(if ansi { "\r\n" } else { "\n" });
        }
        let saved = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(text.as_bytes())?;
                file.sync_all()
            });
        match saved {
            Ok(()) => {
                self.last_op = Some(LastOp {
                    kind: "save-selection",
                    report: OpReport {
                        files: paths.len(),
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!(
                "{}: {error}",
                tn_fs::FsError::from_io(&error, &target).code()
            )),
        }
    }

    /// «Загрузить выделение из файла»: отметить те пути, что ещё на месте.
    pub fn load_selection_file(&mut self) -> Outcome {
        let side = self.active;
        let source = self.pane(side).location().join(SELECTION_FILE);
        let text = match std::fs::read_to_string(&source) {
            Ok(text) => text,
            Err(error) => {
                return Outcome::Error(format!(
                    "{}: {error}",
                    tn_fs::FsError::from_io(&error, &source).code()
                ));
            }
        };
        let paths: Vec<PathBuf> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        if paths.is_empty() {
            return Outcome::Error("selection-empty".to_string());
        }
        let count = self.pane_mut(side).restore_marks(&paths);
        if count == 0 {
            return Outcome::Error("nothing-restored".to_string());
        }
        Outcome::Done
    }

    /// «Загрузить выделение из буфера»: наш буфер путей.
    pub fn load_selection_from_clipboard(&mut self) -> Outcome {
        let side = self.active;
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Outcome::Error("clipboard-empty".to_string());
        };
        let paths = clipboard.paths.clone();
        if paths.is_empty() {
            return Outcome::Error("clipboard-empty".to_string());
        }
        let count = self.pane_mut(side).restore_marks(&paths);
        if count == 0 {
            return Outcome::Error("nothing-restored".to_string());
        }
        Outcome::Done
    }

    /// Текст командной строки — для вида и протокола.
    pub fn command_line(&self) -> &str {
        &self.command_line
    }

    /// История ввода — свежие в конце.
    pub fn command_history(&self) -> &[String] {
        &self.command_history
    }

    /// Последний вывод команды.
    pub fn command_output(&self) -> Option<&str> {
        self.command_output.as_deref()
    }

    /// Ввод в командную строку: буквы дописываются в конец.
    pub fn command_line_type(&mut self, text: &str) -> Outcome {
        self.command_line.push_str(text);
        Outcome::Done
    }

    /// Строка целиком (для протокола и тестов).
    /// Очистить строку ввода: набранное не должно переживать смену задачи.
    pub fn command_line_clear(&mut self) -> Outcome {
        self.command_line.clear();
        self.command_history_index = None;
        Outcome::Done
    }

    pub fn command_line_set(&mut self, text: &str) -> Outcome {
        self.command_line = text.to_string();
        Outcome::Done
    }

    /// «Копировать путь в командную строку»: путь под курсором.
    ///
    /// В кавычках: путь с пробелами иначе развалится на аргументы. Если строка
    /// не пуста — дописываем через пробел, а не затираем набранное.
    pub fn command_line_take_path(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = entry.path().display().to_string();
        if !self.command_line.is_empty() && !self.command_line.ends_with(' ') {
            self.command_line.push(' ');
        }
        self.command_line.push('"');
        self.command_line.push_str(&path);
        self.command_line.push('"');
        Outcome::Done
    }

    /// История командной строки: `-1` — назад, `1` — вперёд.
    pub fn command_line_step(&mut self, delta: isize) -> Outcome {
        if self.command_history.is_empty() {
            return Outcome::Error("history-empty".to_string());
        }
        let last = self.command_history.len() as isize - 1;
        let next = match self.command_history_index {
            Some(index) => (index as isize + delta).clamp(0, last),
            None if delta < 0 => last,
            None => return Outcome::Error("history-empty".to_string()),
        };
        self.command_history_index = Some(next as usize);
        self.command_line = self.command_history[next as usize].clone();
        Outcome::Done
    }

    /// Выполнить строку в каталоге активной панели и показать вывод.
    ///
    /// Это не «консоль» с pty: процесс запускается, вывод собирается и
    /// показывается отчётом. Так видно результат и в окне, и в протоколе, а
    /// интерактивные программы (vim, top) — отдельная задача.
    pub fn command_line_exec(&mut self) -> Outcome {
        let line = self.command_line.trim().to_string();
        if line.is_empty() {
            return Outcome::Error("command-line-empty".to_string());
        }
        let dir = self.pane(self.active).location().to_path_buf();
        let shell = if cfg!(windows) { "cmd" } else { "sh" };
        let flag = if cfg!(windows) { "/C" } else { "-c" };
        let output = std::process::Command::new(shell)
            .arg(flag)
            .arg(&line)
            .current_dir(&dir)
            .output();
        let output = match output {
            Ok(output) => output,
            Err(error) => return Outcome::Error(format!("command-failed: {error}")),
        };
        let mut text = String::new();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for part in [stdout.as_ref(), stderr.as_ref()] {
            let trimmed = part.trim_end();
            if !trimmed.is_empty() {
                text.push_str(trimmed);
                text.push('\n');
            }
        }
        let code = output.status.code().unwrap_or(-1);
        text.push_str(&format!("код возврата: {code}"));
        self.command_output = Some(text.clone());
        if !self.command_history.iter().any(|item| item == &line) {
            self.command_history.push(line.clone());
            while self.command_history.len() > COMMAND_HISTORY_LIMIT {
                self.command_history.remove(0);
            }
        }
        self.command_history_index = None;
        self.last_op = Some(LastOp {
            kind: "command",
            report: OpReport {
                files: 1,
                ..OpReport::default()
            },
        });
        self.dialog_open(Dialog::report(&format!("Команда: {line}"), text, Some(dir.display().to_string())))
    }


    /// «Сохранить выделение»: запомнить пути отмеченного набора.
    /// Открыть каталог под курсором активной панели в указанной панели.
    ///
    /// Так же работает `Ctrl+←`/`Ctrl+→` в TC: «Открыть каталог/архив в левой /
    /// правой панели». Если под курсором файл, открывается его каталог — иначе
    /// команда была бы привязана к виду строки.
    /// «Открыть папку в новой вкладке»: каталог под курсором — новой вкладкой
    /// указанной панели. Вкладка становится активной, как и `Ctrl+T`.
    pub fn open_tab_on(&mut self, side: Side) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = if entry.is_dir() {
            entry.path().to_path_buf()
        } else {
            match entry.path().parent() {
                Some(parent) => parent.to_path_buf(),
                None => return Outcome::Error("no-parent".to_string()),
            }
        };
        self.tabs_mut(side).open(path.clone());
        match self.load(side, &path, false) {
            Ok(()) => Outcome::Done,
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    pub fn open_cursor_dir_in(&mut self, target: Side) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = if entry.is_dir() {
            entry.path().to_path_buf()
        } else {
            match entry.path().parent() {
                Some(parent) => parent.to_path_buf(),
                None => return Outcome::Error("no-parent".to_string()),
            }
        };
        self.navigate(target, &path)
    }

    pub fn save_selection(&mut self) -> Outcome {
        let paths = self.pane(self.active).mark_paths();
        if paths.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        self.saved_selection = paths;
        Outcome::Done
    }

    /// «Восстановить выделение»: отметить сохранённое, что ещё на месте.
    pub fn restore_selection(&mut self) -> Outcome {
        if self.saved_selection.is_empty() {
            return Outcome::Error("nothing-saved".to_string());
        }
        let saved = self.saved_selection.clone();
        let count = self.pane_mut(self.active).restore_marks(&saved);
        if count == 0 {
            return Outcome::Error("nothing-restored".to_string());
        }
        Outcome::Done
    }

    /// Сколько путей сохранено — для `state` и проверок.
    pub fn saved_selection(&self) -> &[PathBuf] {
        &self.saved_selection
    }

    /// Последний отчёт о суммах.
    pub fn last_checksums(&self) -> Option<&jobs::DigestReport> {
        self.last_checksums.as_ref()
    }

    /// «Сравнить по содержимому…»: файл под курсором против файла другой панели.
    ///
    /// Сравнение — по байтам, без чтения целиком в память: два потока по 64 КиБ.
    /// Итог — в окне отчёта: «одинаковые» или первое расхождение с номером байта.
    pub fn compare_by_content(&mut self) -> Outcome {
        let left = self.pane(Side::Left).cursor_entry().cloned();
        let right = self.pane(Side::Right).cursor_entry().cloned();
        let (Some(left), Some(right)) = (left, right) else {
            return Outcome::Error("empty-pane".to_string());
        };
        if left.kind() != EntryKind::File {
            return Outcome::Error(format!("not-a-file: {}", left.path().display()));
        }
        if right.kind() != EntryKind::File {
            return Outcome::Error(format!("not-a-file: {}", right.path().display()));
        }
        let body = match tn_fs::compare::compare_files(left.path(), right.path()) {
            Ok(report) => report.line(
                &left.path().display().to_string(),
                &right.path().display().to_string(),
            ),
            Err(error) => return Outcome::Error(format!("{}: {error}", error.code())),
        };
        self.dialog_open(Dialog::report("Сравнить по содержимому", body, None))
    }

    /// «Посчитать CRC-суммы…»: файлы под отметкой, а если её нет — под курсором.
    pub fn checksums_count(&mut self) -> Outcome {
        let side = self.active;
        let files = self.files_for_checksums(side);
        if files.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        Outcome::Queued(self.jobs.enqueue_digest(files))
    }

    /// Файлы, для которых считаются суммы: отмеченные файлы или файл под курсором.
    fn files_for_checksums(&self, side: Side) -> Vec<PathBuf> {
        let pane = self.pane(side);
        let marked: Vec<PathBuf> = pane
            .marked()
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if !marked.is_empty() {
            return marked;
        }
        match pane.cursor_entry() {
            Some(entry) if entry.kind() == EntryKind::File => vec![entry.path().to_path_buf()],
            _ => Vec::new(),
        }
    }

    /// «Проверить CRC-суммы…»: файл-список `.sfv` под курсором.
    pub fn checksums_verify(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() != EntryKind::File {
            return Outcome::Error("not-a-file".to_string());
        }
        let extension = entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if extension != "sfv" {
            return Outcome::Error(format!("unsupported-checksum-list: {extension}"));
        }
        match tn_fs::verify_sfv(entry.path()) {
            Ok(rows) if rows.is_empty() => {
                self.dialog_open(Dialog::report(
                    "Проверить CRC-суммы",
                    "список пуст: проверять нечего".to_string(),
                    Some(entry.display().to_string()),
                ))
            }
            Ok(rows) => {
                let bad = rows.iter().filter(|row| !row.ok()).count();
                let mut body = rows.iter().map(tn_fs::VerifyRow::line).collect::<Vec<_>>();
                body.push(format!(
                    "итого: {} файлов, расхождений {bad}",
                    rows.len()
                ));
                self.dialog_open(Dialog::report(
                    "Проверить CRC-суммы",
                    body.join("\n"),
                    Some(entry.display().to_string()),
                ))
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// «Разбить файл…»: спросить размер части.
    pub fn ask_split(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() != EntryKind::File {
            return Outcome::Error("not-a-file".to_string());
        }
        self.dialog_open(Dialog::split(
            &entry.path().display().to_string(),
            &format!("{}", tn_fs::DEFAULT_PART_SIZE / (1024 * 1024)) .replace("1", "1M"),
        ))
    }

    /// Размер части из строки: `700K`, `1M`, `1024` (байт).
    pub fn apply_split(&mut self, size: &str) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let Some(part) = parse_size(size) else {
            return Outcome::Error("bad-size".to_string());
        };
        match tn_fs::split_file(entry.path(), part) {
            Ok(parts) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "split",
                    report: OpReport {
                        files: parts.len(),
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// «Собрать файлы…»: часть под курсором и следующие за ней.
    pub fn join_parts_here(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if tn_fs::part_index(entry.path()).is_none() {
            return Outcome::Error("not-a-part".to_string());
        }
        match tn_fs::join_parts(entry.path()) {
            Ok(base) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "join",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                let _ = base;
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// «Изменить атрибуты…»: показать текущие права в поле.
    pub fn ask_attributes(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        // На Unix диалог показывает права (`rwxr-xr-x`), на Windows — четыре атрибута
        // TC (`r--a`). Различие живёт в `tn_fs::attributes`, а не во вьюхе.
        let current = match tn_fs::attributes::current_text(entry.path()) {
            Ok(text) => text,
            Err(error) => return Outcome::Error(format!("{}: {error}", error.code())),
        };
        self.dialog_open(Dialog::attributes(&entry.path().display().to_string(), &current))
    }

    /// Применить строку диалога к элементу под курсором: права (`rwxr-xr-x` / `755`)
    /// на Unix, атрибуты (`r-sa`) на Windows.
    pub fn apply_attributes(&mut self, text: &str) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        match tn_fs::attributes::apply_text(entry.path(), text) {
            Ok(()) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "attributes",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// «Создать ярлык…»: ярлык на файл под курсором кладётся в другую панель
    /// (так это делает TC: ярлык виден рядом с целью, когда панели в одном месте).
    pub fn create_shortcut_here(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Parent {
            return Outcome::Error("nothing-selected".to_string());
        }
        let other = self.active.other();
        let destination = self.pane(other).location().to_path_buf();
        match tn_fs::create_shortcut(entry.path(), &destination) {
            Ok(link) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "shortcut",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                let _ = link;
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// `Alt+Enter`: окно свойств элемента под курсором.
    ///
    /// Метаданные снимает `tn_fs::properties` (перенос из первой версии), строки
    /// собираются здесь: у окна свойств нет своей логики, только чтение.
    pub fn show_properties(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = entry.path();
        match tn_fs::properties::read_properties(path) {
            Ok(props) => {
                let name = entry.display().to_string();
                let body = properties_text(&props);
                self.dialog_open(Dialog::properties(
                    &name,
                    body,
                    Some(path.display().to_string()),
                ))
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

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
    ///
    /// Текст читает `tn_fs::read_text_file` (кодировка, концы строк, предел),
    /// двоичный файл показывается hex-дампом: `tn_core::preview` и `PagedFile`.
    pub fn open_view_path(&mut self, path: &Path) -> Outcome {
        // Пока отдельное окно не сказало свою высоту, действует текстовый
        // экран: `F3` в TUI не должен зависеть от размера окна GPUI.
        self.viewer_rows = None;
        // Картинка узнаётся по сигнатуре до чтения текста: иначе PNG открывался
        // бы hex-дампом, хотя это картинка (`fm-fs/src/preview.rs`, перенос).
        if let Some(image) = tn_fs::image_info(path) {
            let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            let mut lines = vec![format!("{} — {}", image.label(), path.display())];
            lines.push(String::new());
            lines.push("Картинка: окно рисует файл целиком, вписанным в окно.".to_string());
            lines.push("Здесь — формат, размеры и размер файла; в текстовом".to_string());
            lines.push("протоколе самой картинки нет.".to_string());
            lines.push(format!("файл: {size} Б"));
            let classes = vec![tn_core::highlight::LineClass::default(); lines.len()];
            self.viewer = Some(Viewer {
                path: path.to_path_buf(),
                lines,
                classes,
                markup: None,
                raw: false,
                scroll: 0,
                bytes: size,
                encoding: tn_fs::TextEncoding::Utf8,
                line_ending: tn_fs::LineEnding::Lf,
                truncated: false,
                binary: true,
                image: Some(image),
                paged: None,
                query: String::new(),
                matches: Vec::new(),
                current: None,
                stamp: tn_fs::file_stamp(path).ok(),
                external_change: false,
                ansi: false,
                ansi_touched: false,
                has_ansi: false,
            });
            return Outcome::Done;
        }
        match tn_fs::read_text_file(path, VIEW_LIMIT) {
            Ok(file) => {
                let diff = file
                    .text
                    .lines()
                    .next()
                    .map(|line| line.starts_with("diff --git") || line.starts_with("--- "))
                    .unwrap_or(false)
                    || path
                        .extension()
                        .map(|ext| matches!(ext.to_string_lossy().as_ref(), "diff" | "patch"))
                        .unwrap_or(false);
                let mut lines: Vec<String> =
                    file.text.split('\n').map(str::to_string).collect();
                // «a\n» в просмотре — одна строка: последний пустой кусок это
                // перевод строки в конце файла, а не отдельная строка.
                if lines.last().is_some_and(String::is_empty) && lines.len() > 1 {
                    lines.pop();
                }
                // `.md` разбирается как разметка (`tn_core::markdown`, перенос из
                // первой версии): заголовки, цитаты и код получают свой тон,
                // а показ идёт по `render` — маркеры скрыты.
                let markup = is_markdown(path).then(|| tn_core::markdown::parse(&lines));
                let classes = match markup.as_ref() {
                    Some(markup) => markup
                        .iter()
                        .map(|line| tn_core::markdown::line_class(&line.kind))
                        .collect(),
                    None => lines
                        .iter()
                        .map(|line| tn_core::highlight::classify(line, diff))
                        .collect(),
                };
                // ANSI первой версии: если в файле есть цвета и человек ещё не
                // трогал переключатель — показываем цветами, а не кашей из `\x1b`.
                let has_ansi = lines.iter().any(|line| tn_core::highlight::has_ansi(line));
                self.viewer = Some(Viewer {
                    path: path.to_path_buf(),
                    lines,
                    classes,
                    markup,
                    raw: false,
                    scroll: 0,
                    bytes: file.size,
                    encoding: file.encoding,
                    line_ending: file.line_ending,
                    truncated: file.truncated,
                    binary: false,
                    image: None,
                    paged: None,
                    query: String::new(),
                    matches: Vec::new(),
                    current: None,
                    stamp: Some(file.stamp),
                    external_change: false,
                    ansi: has_ansi,
                    ansi_touched: false,
                    has_ansi,
                });
                Outcome::Done
            }
            // Двоичный файл — не отказ, а другой вид: hex-дамп, как в первой версии.
            Err(tn_fs::FsError::NotText { path }) => {
                let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                let stamp = tn_fs::file_stamp(&path).ok();
                self.viewer = Some(Viewer {
                    path: path.clone(),
                    lines: Vec::new(),
                    classes: Vec::new(),
                    markup: None,
                    raw: false,
                    scroll: 0,
                    bytes: size,
                    encoding: tn_fs::TextEncoding::Utf8,
                    line_ending: tn_fs::LineEnding::Lf,
                    truncated: false,
                    binary: true,
                    image: None,
                    paged: Some(tn_fs::PagedFile::new(
                        path,
                        size,
                        tn_fs::TextEncoding::Utf8,
                    )),
                    query: String::new(),
                    matches: Vec::new(),
                    current: None,
                    stamp,
                    external_change: false,
                    ansi: false,
                    ansi_touched: false,
                    has_ansi: false,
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

    /// Заголовок просмотра: путь, кодировка, концы строк, размер — всё, что
    /// человеку нужно знать про показанное.
    pub fn viewer_title(&self) -> Option<String> {
        let viewer = self.viewer.as_ref()?;
        if let Some(image) = viewer.image.as_ref() {
            return Some(format!(
                "{} — {} · {} Б",
                viewer.path.display(),
                image.label(),
                viewer.bytes
            ));
        }
        let mut title = format!(
            "{} — {} строк, {}, {}",
            viewer.path().display(),
            viewer.line_count(),
            human_size(viewer.bytes),
            viewer.encoding().label()
        );
        if viewer.binary() {
            title.push_str(" · hex");
        }
        if !viewer.binary() && viewer.line_ending() == tn_fs::LineEnding::Crlf {
            title.push_str(" · CRLF");
        }
        if viewer.truncated() {
            title.push_str(" · показано начало");
        }
        if let Some(hit) = viewer.hit() {
            title.push_str(&format!(
                " · найдено {}/{} в строке {hit}",
                viewer.current_match().unwrap_or(0),
                viewer.matches()
            ));
        }
        Some(title)
    }

    /// Картинка в просмотре: путь и формат с размерами — окно рисует её саму,
    /// а не hex-дамп. `None` — обычный файл (текст или двоичный).
    pub fn viewer_image(&self) -> Option<(&std::path::Path, &tn_fs::ImageInfo)> {
        let viewer = self.viewer.as_ref()?;
        let info = viewer.image.as_ref()?;
        Some((viewer.path(), info))
    }

    pub fn viewer_rows(&self) -> Vec<ViewerRow> {
        match self.viewer.as_ref() {
            Some(viewer) => viewer.rows(self.viewer_rows_count()),
            None => Vec::new(),
        }
    }

    /// Сколько строк файла видно: отдельное окно говорит само, текстовый
    /// экран — столько же, сколько строк панели, минус заголовок.
    fn viewer_rows_count(&self) -> usize {
        self.viewer_rows
            .unwrap_or_else(|| self.window_rows.saturating_sub(1))
            .max(1)
    }

    /// Отдельное окно `F3`/`F4` сообщает, сколько строк текста оно вмещает.
    /// `None` возвращает текстовому экрану прежнее правило (`window_rows - 1`).
    pub fn set_viewer_rows(&mut self, rows: Option<usize>) {
        let rows = rows.map(|rows| rows.clamp(1, 500));
        if rows != self.viewer_rows {
            self.viewer_rows = rows;
        }
    }

    /// Сколько строк сейчас считается видимыми в просмотре/правке. Нужно
    /// окну, чтобы не обновлять модель, когда число не изменилось.
    pub fn viewer_capacity(&self) -> usize {
        self.viewer_rows_count()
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

    /// Поиск в просмотре: все совпадения, текущее — первое.
    pub fn viewer_search(&mut self, query: &str) -> Outcome {
        if query.trim().is_empty() {
            return Outcome::Error("empty-query".to_string());
        }
        let visible = self.viewer_rows_count();
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.binary() {
            return Outcome::Error("binary-file".to_string());
        }
        match viewer.search(query) {
            Some(_) => {
                if let Some(line) = viewer.matches.first().copied() {
                    viewer.scroll_to(line, visible);
                }
                Outcome::Done
            }
            None => Outcome::Error("no-match".to_string()),
        }
    }

    /// Следующее (`n`) или предыдущее (`N`) совпадение.
    pub fn viewer_next_match(&mut self, delta: isize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        match viewer.step_match(delta, visible) {
            Some(_) => Outcome::Done,
            None => Outcome::Error("no-match".to_string()),
        }
    }

    /// `F8`/`Shift+F8`: следующая/предыдущая ошибка или предупреждение в логе.
    pub fn viewer_next_problem(&mut self, delta: isize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        match viewer.step_problem(delta, visible) {
            Some(_) => Outcome::Done,
            None => Outcome::Error("no-problem".to_string()),
        }
    }

    /// Включены ли ANSI-цвета в просмотре.
    pub fn viewer_ansi_enabled(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.ansi())
    }

    /// Есть ли в открытом файле ANSI: окно рисует переключатель только тогда.
    pub fn viewer_has_ansi(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.has_ansi())
    }

    /// `Ctrl+Shift+A` в просмотре: цвета против вырезанных последовательностей.
    pub fn viewer_toggle_ansi(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        viewer.toggle_ansi();
        Outcome::Done
    }

    /// Явная установка: `on`/`off` из протокола и кнопки окна.
    pub fn viewer_set_ansi(&mut self, ansi: bool) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        viewer.set_ansi(ansi);
        Outcome::Done
    }

    /// Есть ли у открытого файла разметка: кнопка «Исходник» живёт только тут.
    pub fn viewer_has_markup(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.has_markup())
    }

    /// Показывать исходник вместо разметки Markdown.
    pub fn viewer_raw_enabled(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.raw())
    }

    /// `Ctrl+Shift+M` в просмотре: красивый рендер ↔ исходник с номерами строк.
    pub fn viewer_toggle_raw(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.toggle_raw() {
            Outcome::Done
        } else {
            Outcome::Error("not-markdown".to_string())
        }
    }

    /// Явная установка режима: `view raw on|off` в протоколе и кнопка окна.
    pub fn viewer_set_raw(&mut self, raw: bool) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.set_raw(raw) {
            Outcome::Done
        } else {
            Outcome::Error("not-markdown".to_string())
        }
    }

    /// Переход к строке в просмотре (с единицы): тот же `scroll_to_line`, что
    /// у первой версии. Для hex-дампа строкой считается строка дампа.
    pub fn viewer_goto_line(&mut self, line: usize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        let last = viewer.line_count().max(1);
        if line == 0 || line > last {
            return Outcome::Error(format!("line-out-of-range: {line} (1..={last})"));
        }
        viewer.scroll_to(line - 1, visible);
        Outcome::Done
    }

    /// Файл изменили снаружи после чтения: окно показывает это, а не молчит.
    pub fn viewer_external_change(&self) -> bool {
        self.viewer
            .as_ref()
            .is_some_and(|viewer| viewer.external_change)
    }

    /// Сравнить метку файла просмотра с той, что была при чтении.
    pub fn watch_viewer_now(&mut self) -> bool {
        let Some(viewer) = self.viewer.as_mut() else {
            return false;
        };
        let changed = match tn_fs::file_stamp(&viewer.path) {
            Ok(stamp) => Some(stamp) != viewer.stamp,
            // Файл исчез — это тоже изменение снаружи.
            Err(_) => true,
        };
        viewer.external_change = changed;
        changed
    }

    /// Тот же опрос, но не чаще `WATCH_EVERY`: его двигает кадр.
    pub fn poll_viewer_watch(&mut self) -> bool {
        if self.viewer.is_none() || self.last_viewer_watch.elapsed() < WATCH_EVERY {
            return false;
        }
        self.last_viewer_watch = Instant::now();
        self.watch_viewer_now()
    }

    /// `F5` в просмотре: перечитать файл с диска, сохранив место чтения.
    ///
    /// Правок здесь нет, поэтому «несохранённого» не бывает: перечитываем
    /// сразу. Место и число видимых строк возвращаются на прежнее, иначе
    /// перечитывание большого лога отбрасывало бы человека в начало.
    pub fn viewer_reload(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        let path = viewer.path.clone();
        let scroll = viewer.scroll();
        // Выбор человека и найденный запрос — часть состояния просмотра, а не
        // файла: `F5` не должен возвращать цвета и забывать «найдено 3/7».
        let ansi = viewer.ansi();
        let ansi_touched = viewer.ansi_touched;
        let raw = viewer.raw();
        let query = viewer.query.clone();
        let current = viewer.current;
        let existing_rows = self.viewer_rows;
        let outcome = self.open_view_path(&path);
        if !matches!(outcome, Outcome::Done) {
            return outcome;
        }
        self.viewer_rows = existing_rows;
        let visible = self.viewer_rows_count();
        if let Some(viewer) = self.viewer.as_mut() {
            // Перечитывание строит новый `Viewer`, поэтому «цвета есть в файле»
            // снова включает показ: уважаем прежний выбор, если он был сделан.
            if ansi_touched {
                viewer.set_ansi(ansi);
            }
            if raw {
                viewer.set_raw(true);
            }
            if !query.is_empty() {
                viewer.search(&query);
                if let (Some(index), Some(last)) = (current, viewer.matches.len().checked_sub(1)) {
                    viewer.current = Some(index.min(last));
                }
            }
            // Место чтения — это смещение, а не номер строки: `scroll_to`
            // центрирует цель, здесь нужен ровно прежний верх окна.
            let last = viewer.line_count().saturating_sub(visible);
            viewer.scroll = scroll.min(last);
            viewer.external_change = false;
        }
        Outcome::Done
    }

    pub fn viewer_close(&mut self) -> Outcome {
        match self.viewer.take() {
            Some(_) => {
                self.viewer_rows = None;
                Outcome::Done
            }
            None => Outcome::Error("no-viewer".to_string()),
        }
    }

    // ---- Правка (F4) ----------------------------------------------------

    /// Открыть редактор на файле под курсором.
    pub fn open_edit(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Dir || entry.kind() == EntryKind::Parent {
            return Outcome::Error(format!("is-a-directory: {}", entry.path().display()));
        }
        self.open_edit_path(entry.path())
    }

    /// Открыть редактор на конкретном файле.
    pub fn open_edit_path(&mut self, path: &Path) -> Outcome {
        self.viewer_rows = None;
        match tn_fs::read_text_file(path, EDIT_LIMIT) {
            Ok(file) => {
                self.editor = Some(Editor {
                    path: path.to_path_buf(),
                    buffer: tn_core::edit::Buffer::from_text(&file.text),
                    encoding: file.encoding,
                    line_ending: file.line_ending,
                    stamp: file.stamp,
                    scroll: 0,
                    truncated: file.truncated,
                    // Проверка — сразу на открытии: файл уже в памяти, ждать правки
                    // незачем. Дальше её двигает `tick` с задержкой.
                    check: tn_core::check::CheckStatus::Unsupported,
                    check_pending: false,
                    colors: Vec::new(),
                    external_change: false,
                    content_hash: tn_fs::content_hash(&file.bytes),
                    bytes: file.bytes,
                    readonly: false,
                    ignored_stamp: None,
                });
                self.viewer = None;
                self.refresh_editor_check();
                self.refresh_editor_colors();
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(format!("{}: {error}", error.code()))
            }
        }
    }

    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    pub fn editor_mut(&mut self) -> Option<&mut Editor> {
        self.editor.as_mut()
    }

    /// Заголовок редактора: путь, кодировка, концы строк, курсор, «изменён».
    pub fn editor_title(&self) -> Option<String> {
        let editor = self.editor.as_ref()?;
        let (row, col) = editor.cursor();
        let mut title = format!(
            "{} — {} строк, {}, {} · {row}:{col}{}",
            editor.path().display(),
            editor.buffer().line_count(),
            editor.encoding().label(),
            editor.line_ending().label(),
            if editor.is_dirty() { " · изменён" } else { "" }
        );
        if editor.truncated() {
            title.push_str(" · открыто начало");
        }
        if editor.external_change {
            title.push_str(" · изменён на диске");
        }
        Some(title)
    }

    pub fn editor_rows(&self) -> Vec<ViewerRow> {
        match self.editor.as_ref() {
            Some(editor) => editor.rows(self.viewer_rows_count()),
            None => Vec::new(),
        }
    }

    /// Состояние автопроверки открытого файла (`None` — редактор закрыт).
    pub fn editor_check(&self) -> Option<&tn_core::check::CheckStatus> {
        self.editor.as_ref().map(Editor::check)
    }

    /// Строка проверки для шапки: `JSON: ошибок нет` или `TOML: строка 3, …`.
    pub fn editor_check_label(&self) -> Option<String> {
        let editor = self.editor.as_ref()?;
        let label = editor.check_label();
        (!label.is_empty()).then_some(label)
    }

    /// Строка файла, на которой стоит маркер ошибки.
    pub fn editor_error_line(&self) -> Option<usize> {
        self.editor.as_ref()?.error_line()
    }

    /// Файл открытого редактора изменили снаружи (после чтения или записи).
    pub fn editor_external_change(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.external_change)
    }

    /// Сравнить отпечаток файла редактора с тем, что был при чтении.
    ///
    /// Возвращает `true`, если снаружи что-то изменилось. Отдельным методом —
    /// чтобы тест спрашивал без часов и без кадров.
    pub fn watch_editor_now(&mut self) -> bool {
        let Some(editor) = self.editor.as_mut() else {
            return false;
        };
        let changed = match tn_fs::file_stamp(&editor.path) {
            // Принятую метку не показываем второй раз: человек уже ответил.
            Ok(stamp) => stamp != editor.stamp && Some(stamp) != editor.ignored_stamp,
            // Файл исчез: это тоже изменение снаружи.
            Err(_) => true,
        };
        editor.external_change = changed;
        changed
    }

    /// Тот же опрос, но не чаще `WATCH_EVERY`: его двигает кадр.
    pub fn poll_editor_watch(&mut self) -> bool {
        if self.editor.is_none() || self.last_editor_watch.elapsed() < WATCH_EVERY {
            return false;
        }
        self.last_editor_watch = Instant::now();
        self.watch_editor_now()
    }

    /// HEX-цвета открытого файла — палитра в редакторе.
    pub fn editor_colors(&self) -> &[tn_core::color::HexColor] {
        match self.editor.as_ref() {
            Some(editor) => &editor.colors,
            None => &[],
        }
    }

    /// Пересчитать палитру по тексту: первый заход — на открытии, дальше — после
    /// каждой правки, чтобы список не расходился с файлом.
    pub fn refresh_editor_colors(&mut self) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        editor.colors = tn_core::color::scan_hex_colors(&editor.buffer.text());
    }

    /// Палитра: выбран цвет номером — диалог замены всех его вхождений.
    pub fn editor_pick_color(&mut self, index: usize) -> Outcome {
        let Some(color) = self.editor_colors().get(index).map(|color| color.hex.clone()) else {
            return Outcome::Error("no-such-color".to_string());
        };
        self.dialog_open(tn_core::dialog::Dialog::color_replace(&color))
    }

    /// Заменить цвет во всём файле (диалог палитры). Возвращает число замен.
    pub fn editor_replace_color(&mut self, old_hex: &str, new_hex: &str) -> Outcome {
        let new_hex = new_hex.trim();
        // Проверяем вход до диска и до буфера: «не HEX» — это ответ, а не тишина.
        let Some(canonical) = tn_core::color::canonical_hex(new_hex.trim_start_matches('#'))
        else {
            return Outcome::Error("not-a-hex-color".to_string());
        };
        let replaced = match self.editor.as_mut() {
            Some(editor) => editor.buffer.replace_all(old_hex, &canonical),
            None => return Outcome::Error("no-editor".to_string()),
        };
        if replaced == 0 {
            return Outcome::Error("no-such-color".to_string());
        }
        self.refresh_editor_colors();
        self.note_editor_change();
        Outcome::Done
    }

    /// Проверить текст редактора прямо сейчас (открытие, запись, конец задержки).
    pub fn refresh_editor_check(&mut self) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let status = tn_core::check::validate_for_path(&editor.path, &editor.buffer.text())
            .unwrap_or(tn_core::check::CheckStatus::Unsupported);
        editor.check = status;
        editor.check_pending = false;
    }

    /// Текст изменился: мелкий файл проверяем сразу, крупный — на ближайшем кадре.
    fn note_editor_change(&mut self) {
        let big = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.buffer.byte_len() > EDIT_CHECK_LIMIT);
        if big {
            if let Some(editor) = self.editor.as_mut() {
                editor.check_pending = true;
            }
            return;
        }
        self.refresh_editor_check();
        self.refresh_editor_colors();
    }

    /// Верх окна редактора — вьюхе он нужен для каретки.
    pub fn editor_window_top(&self) -> usize {
        match self.editor.as_ref() {
            Some(editor) => editor.window_top(self.viewer_rows_count()),
            None => 0,
        }
    }

    /// Колесо в окне правки: листает окно, каретка стоит на месте.
    ///
    /// Одна дверь для окна и протокола (`editor scroll up|down`), как у колеса
    /// панели: считать строки по высоте главного окна здесь нельзя.
    pub fn editor_scroll(&mut self, delta: isize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.scroll_by(delta, visible);
        Outcome::Done
    }

    /// Клик мышью в тексте: каретка на строку и колонку (обе с нуля).
    /// Колонку окно считает по ширине моноширинного знака, модель подрезает
    /// её по длине строки — так клик за концом строки ставит каретку в конец.
    pub fn editor_set_cursor(&mut self, row: usize, col: usize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.buffer.set_cursor(row, col);
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// `F2` в редакторе: записать файл той же кодировкой и теми же концами строк.
    ///
    /// Если файл изменили снаружи, запись не проходит: молча затереть чужую
    /// правку хуже, чем сказать о ней (`FS-SAFETY.md` §2).
    pub fn editor_save(&mut self) -> Outcome {
        self.save_editor(false)
    }

    /// Сознательная перезапись (`OverwriteEditor`): человек увидел баннер
    /// «файл изменён снаружи» и решил, что его правка важнее чужой.
    pub fn editor_overwrite(&mut self) -> Outcome {
        self.save_editor(true)
    }

    fn save_editor(&mut self, force: bool) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.readonly {
            return Outcome::Error("read-only".to_string());
        }
        if editor.truncated {
            return Outcome::Error("truncated-file: saving a partial buffer is disabled".to_string());
        }
        if !force {
            let current = match tn_fs::file_stamp(&editor.path) {
                Ok(stamp) => stamp,
                Err(error) => {
                    return Outcome::Error(format!("{}: {error}", error.code()));
                }
            };
            // Метки мало: та же длина и та же секунда не значат тот же файл.
            let same_bytes = tn_fs::file_content_hash(&editor.path)
                .map(|hash| hash == editor.content_hash)
                .unwrap_or(false);
            if current != editor.stamp || !same_bytes {
                return Outcome::Error("changed-on-disk".to_string());
            }
        }
        match tn_fs::write_text_file(
            &editor.path,
            &editor.buffer.text(),
            editor.encoding,
            editor.line_ending,
        ) {
            Ok(written) => {
                editor.stamp = written.stamp;
                editor.content_hash = tn_fs::content_hash(&written.bytes);
                editor.bytes.clear();
                editor.external_change = false;
                editor.ignored_stamp = None;
                editor.buffer.mark_saved();
                editor.follow_cursor(visible);
                // Панель обязана увидеть новый размер: перечитываем каталог.
                self.refresh_both();
                // Запись — тоже повод проверить: файл мог быть поправлен целиком.
                self.refresh_editor_check();
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// `Esc` в редакторе: с изменениями не закрываем — сначала `F2`.
    pub fn editor_close(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.is_dirty() {
            return Outcome::Error("unsaved".to_string());
        }
        self.editor = None;
        self.viewer_rows = None;
        Outcome::Done
    }

    // ---- Возможности редактора из первой версии (F4) ---------------------

    /// Режим «только чтение» этого окна.
    pub fn editor_read_only(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| editor.readonly)
    }

    /// Переключатель «только чтение»: правки и смена концов строк запрещены,
    /// перечитывание с диска — разрешено.
    pub fn editor_toggle_read_only(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.readonly = !editor.readonly;
        Outcome::Done
    }

    /// Явная установка режима: так окно и протокол не зависят от текущего флага.
    pub fn editor_set_read_only(&mut self, read_only: bool) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.readonly = read_only;
        Outcome::Done
    }

    /// Смена кодировки открытого файла.
    ///
    /// Только на чистом буфере: после правки текст уже не те байты на диске, и
    /// «перекодировать» его значило бы выдумать содержимое. Байты берём из кэша
    /// чтения, а если он уже освобождён — перечитываем файл, но только когда он
    /// не изменился снаружи.
    pub fn editor_set_encoding(&mut self, label: &str) -> Outcome {
        let Some(target) = tn_fs::TextEncoding::from_label(label) else {
            return Outcome::Error(format!("unknown-encoding: {label}"));
        };
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.truncated {
            return Outcome::Error("truncated-file".to_string());
        }
        if editor.encoding == target {
            return Outcome::Done;
        }
        if editor.is_dirty() {
            return Outcome::Error("encoding-locked: save or reload first".to_string());
        }
        let stamp = editor.stamp;
        let path = editor.path.clone();
        let bytes = if editor.bytes.is_empty() {
            match tn_fs::read_text_file(&path, EDIT_LIMIT) {
                Ok(file) if file.stamp == stamp => file.bytes,
                Ok(_) => return Outcome::Error("changed-on-disk".to_string()),
                Err(error) => return Outcome::Error(format!("{}: {error}", error.code())),
            }
        } else {
            editor.bytes.clone()
        };
        let text = tn_fs::decode_file_bytes(&bytes, target);
        if let Some(editor) = self.editor.as_mut() {
            editor.buffer = tn_core::edit::Buffer::from_text(&text);
            // Новая кодировка — тот же файл с кареткой в начале: окно тоже
            // возвращаем к началу, иначе строка курсора осталась бы за экраном.
            editor.scroll = 0;
            editor.encoding = target;
            editor.bytes = bytes;
            editor.external_change = false;
        }
        self.refresh_editor_check();
        self.refresh_editor_colors();
        Outcome::Done
    }

    /// Следующая кодировка по списку: компактная замена выпадающему списку
    /// первой версии, где окно не рисует собственный дропдаун.
    pub fn editor_cycle_encoding(&mut self) -> Outcome {
        let Some(current) = self.editor.as_ref().map(|editor| editor.encoding()) else {
            return Outcome::Error("no-editor".to_string());
        };
        let all = tn_fs::TextEncoding::ALL;
        let index = all
            .iter()
            .position(|encoding| *encoding == current)
            .unwrap_or(0);
        let next = all[(index + 1) % all.len()];
        self.editor_set_encoding(next.label())
    }

    /// Смена концов строк: файл переписывается только при `F2`, но буфер уже
    /// считается изменённым — иначе «ничего не произошло» было бы неправдой.
    pub fn editor_set_line_ending(&mut self, label: &str) -> Outcome {
        let Some(ending) = tn_fs::LineEnding::from_label(label) else {
            return Outcome::Error(format!("unknown-line-ending: {label}"));
        };
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.readonly {
            return Outcome::Error("read-only".to_string());
        }
        if editor.line_ending == ending {
            return Outcome::Done;
        }
        editor.line_ending = ending;
        editor.buffer.mark_dirty();
        Outcome::Done
    }

    /// Клик по концу строки в статусе первой версии: `LF` ↔ `CRLF`.
    pub fn editor_toggle_line_ending(&mut self) -> Outcome {
        let Some(current) = self.editor.as_ref().map(|editor| editor.line_ending) else {
            return Outcome::Error("no-editor".to_string());
        };
        let next = match current {
            tn_fs::LineEnding::Lf => tn_fs::LineEnding::Crlf,
            tn_fs::LineEnding::Crlf => tn_fs::LineEnding::Lf,
        };
        self.editor_set_line_ending(next.label())
    }

    /// Переход к строке (нумерация с единицы, как в диалоге `Ctrl+G`).
    pub fn editor_goto_line(&mut self, line: usize) -> Outcome {
        let visible = self.viewer_rows_count();
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let last = editor.buffer.line_count().max(1);
        if line == 0 || line > last {
            return Outcome::Error(format!("line-out-of-range: {line} (1..={last})"));
        }
        editor.buffer.set_cursor(line - 1, 0);
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// `F5`: перечитать файл с диска. Черновик не теряем молча — без `force`
    /// отказываем, а решение «перечитать и потерять правки» принимает диалог.
    pub fn editor_reload(&mut self) -> Outcome {
        self.reload_editor(false)
    }

    /// То же, но сознательно поверх несохранённых правок.
    pub fn editor_reload_force(&mut self) -> Outcome {
        self.reload_editor(true)
    }

    fn reload_editor(&mut self, force: bool) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if !force && editor.is_dirty() {
            return Outcome::Error("unsaved: reload refuses to drop the buffer".to_string());
        }
        let path = editor.path.clone();
        let cursor = editor.cursor();
        let readonly = editor.readonly;
        let visible = self.viewer_rows_count();
        match tn_fs::read_text_file(&path, EDIT_LIMIT) {
            Ok(file) => {
                self.editor = Some(Editor {
                    path,
                    buffer: tn_core::edit::Buffer::from_text(&file.text),
                    encoding: file.encoding,
                    line_ending: file.line_ending,
                    stamp: file.stamp,
                    scroll: 0,
                    truncated: file.truncated,
                    check: tn_core::check::CheckStatus::Unsupported,
                    check_pending: false,
                    colors: Vec::new(),
                    external_change: false,
                    content_hash: tn_fs::content_hash(&file.bytes),
                    bytes: file.bytes,
                    readonly,
                    ignored_stamp: None,
                });
                if let Some(editor) = self.editor.as_mut() {
                    editor.buffer.set_cursor(cursor.0, cursor.1);
                    editor.follow_cursor(visible);
                }
                self.refresh_editor_check();
                self.refresh_editor_colors();
                Outcome::Done
            }
            Err(error) => Outcome::Error(format!("{}: {error}", error.code())),
        }
    }

    /// «Игнорировать» в баннере внешней правки: метка на диске становится
    /// точкой отсчёта, буфер остаётся наш. `F2` после этого всё равно спросит.
    pub fn editor_ignore_external_change(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let stamp = tn_fs::file_stamp(&editor.path).ok();
        editor.ignored_stamp = stamp;
        editor.external_change = false;
        Outcome::Done
    }

    /// Напечатанный символ или вставленный текст.
    pub fn editor_type(&mut self, text: &str) -> Outcome {
        let visible = self.viewer_rows_count();
        let changed = match self.editor.as_mut() {
            Some(editor) => {
                let changed = editor.buffer.insert(text);
                editor.follow_cursor(visible);
                changed
            }
            None => return Outcome::Error("no-editor".to_string()),
        };
        if changed {
            if let Some(editor) = self.editor.as_mut() {
                editor.check_pending = true;
            }
            self.note_editor_change();
        }
        Outcome::Done
    }

    /// Клавиши редактора: одна дверь для окна и протокола.
    pub fn editor_press(&mut self, text: &str) -> Option<Outcome> {
        let visible = self.viewer_rows_count();
        let editor = self.editor.as_mut()?;
        let page = visible.max(1);
        let outcome = match text {
            "enter" => {
                if editor.buffer.newline() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "backspace" => {
                if editor.buffer.backspace() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "delete" => {
                if editor.buffer.delete_forward() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "up" => {
                editor.buffer.move_up(1);
                Outcome::Done
            }
            "down" => {
                editor.buffer.move_down(1);
                Outcome::Done
            }
            "left" => {
                editor.buffer.move_left();
                Outcome::Done
            }
            "right" => {
                editor.buffer.move_right();
                Outcome::Done
            }
            "home" => {
                editor.buffer.home();
                Outcome::Done
            }
            "end" => {
                editor.buffer.end();
                Outcome::Done
            }
            "pageup" => {
                editor.buffer.move_up(page);
                Outcome::Done
            }
            "pagedown" => {
                editor.buffer.move_down(page);
                Outcome::Done
            }
            "ctrl-home" => {
                editor.buffer.to_start();
                Outcome::Done
            }
            "ctrl-end" => {
                editor.buffer.to_end();
                Outcome::Done
            }
            "tab" => {
                if editor.buffer.indent("    ") {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "shift-tab" => {
                if editor.buffer.outdent(4) {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            // `Ctrl+M` — привычка первой версии, `Ctrl+B` — наша: обе ведут к паре.
            "ctrl-b" | "ctrl-m" => {
                if editor.buffer.jump_to_bracket() {
                    Outcome::Done
                } else {
                    return None;
                }
            }
            "f5" => return Some(self.editor_reload()),
            "ctrl-z" => {
                if editor.buffer.undo() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "ctrl-y" => {
                if editor.buffer.redo() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "f2" => return Some(self.editor_save()),
            "escape" => return Some(self.editor_close()),
            other => {
                let chord = tn_core::keys::Chord::parse(other)?;
                match chord.key {
                    tn_core::keys::Key::Char(ch)
                        if !chord.ctrl && !chord.alt && !ch.is_control() =>
                    {
                        // `Chord` хранит букву заглавной (подписи клавиш), а в текст
                        // идёт то, что человек набрал: с `Shift` — заглавная.
                        let typed = if chord.shift {
                            ch
                        } else {
                            ch.to_lowercase().next().unwrap_or(ch)
                        };
                        if editor.buffer.insert(&typed.to_string()) {
                            editor.check_pending = true;
                        }
                        Outcome::Done
                    }
                    _ => return None,
                }
            }
        };
        let pending = {
            let editor = self.editor.as_mut()?;
            editor.follow_cursor(visible);
            editor.check_pending
        };
        if pending {
            self.note_editor_change();
        }
        Some(outcome)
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
        if self.pane(side).cursor_entry().is_some_and(|entry| entry.kind() == EntryKind::Parent) {
            return Outcome::Error("nothing-selected".to_string());
        }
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
        // Форма массового переименования: превью пересчитывается на каждый
        // символ, иначе «заменить» пришлось бы проверять вслепую.
        self.refresh_mass_rename();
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
        self.refresh_mass_rename();
        Outcome::Done
    }


    /// `Tab` в форме: перейти к следующему полю и пересчитать превью.
    pub fn dialog_step_field(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.step_field(delta);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Перейти к полю по номеру (мышь, протокол). Номер — с нуля, как в форме.
    pub fn dialog_focus_field(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.focus_field(index);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Поставить курсор списка выбора на строку (клик мышью в окне).
    pub fn dialog_pick_to(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.pick_to(index);
        }
        Outcome::Done
    }

    /// Цифра в списке выбора: строка `1`…`9` и сразу `Enter`, как в истории TC.
    /// Номер за пределом списка ничего не делает — окно остаётся открытым.
    pub fn dialog_pick_number(&mut self, text: &str) -> Outcome {
        let Some(digit) = digit_of(text) else {
            return Outcome::Done;
        };
        let index = digit.saturating_sub(1);
        let moved = self
            .dialog
            .as_mut()
            .map(|dialog| dialog.pick_to(index))
            .unwrap_or(false);
        if moved {
            return self.dialog_accept();
        }
        Outcome::Done
    }

    /// Стрелка в списке выбора (`DialogKind::Pick`).
    pub fn dialog_pick_step(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.pick_step(delta);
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
        if let Some(plan) = self.pending_undo.take() && !plan.is_empty() {
            self.undo_log.push(plan);
            if self.undo_log.len() > Self::UNDO_DEPTH { self.undo_log.remove(0); }
        }
        // Форма массового переименования закрыта — её снимок тоже.
        self.mass_rename = None;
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
            // Форма массового переименования отменена: её снимок больше не нужен.
            self.mass_rename = None;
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
            // У свойств нет действия: окно прочитано и закрывается.
            DialogKind::ColorReplace => {
                // Диалог к этому моменту уже снят (`self.dialog = None` выше),
                // поэтому старый цвет и новый HEX берутся из снимка `dialog`.
                let old_hex = dialog.context.clone().unwrap_or_default();
                return self.editor_replace_color(&old_hex, &dialog.text);
            }
            DialogKind::Split => {
                // Диалог уже снят — снимок `dialog` держит введённый размер.
                self.apply_split(&dialog.text)
            }
            DialogKind::Attributes => self.apply_attributes(&dialog.text),
            // Поиск: три поля формы. Поля читаются до начала обхода — форма
            // закрывается сразу, дальше идёт задача в очереди.
            DialogKind::Search => match choice {
                Choice::Ok => {
                    let fields = dialog.fields();
                    let mask = fields.first().cloned().unwrap_or_default();
                    let content = fields.get(1).cloned().unwrap_or_default();
                    let subdirs = !matches!(
                        fields.get(2).map(|value| value.trim().to_lowercase()),
                        Some(value) if value == "нет" || value == "no" || value == "n" || value == "0"
                    );
                    self.search_start(&mask, &content, subdirs)
                }
                _ => Outcome::Done,
            },
            DialogKind::Pick => self.apply_pick(&dialog),
            DialogKind::Path => {
                let path = PathBuf::from(dialog.text.trim());
                self.navigate(self.active, &path)
            }
            DialogKind::Properties | DialogKind::Report => Outcome::Done,
            // Массовое переименование: план уже посчитан, остаётся выполнить пары.
            // Поля приходят аргументом — диалог к этому моменту уже закрыт.
            DialogKind::MassRename => match choice {
                Choice::Ok => self.apply_mass_rename(&dialog.fields()),
                _ => Outcome::Done,
            },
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
        // Отложенная проверка крупного файла: кадр делает её сам, а не набор.
        let pending = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.check_pending);
        if pending {
            self.refresh_editor_check();
        }
        self.poll_editor_watch();
        self.poll_viewer_watch();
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
        self.sync_thumbs();
        self.sync_quick();
        self.poll_watch();
        self.poll_editor_watch();
        self.poll_viewer_watch();
        // Отложенная автопроверка: крупный файл проверяется раз в кадр, а не на
        // каждую букву — и кадр знает, что работа ещё есть.
        let pending_check = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.check_pending);
        if pending_check {
            self.refresh_editor_check();
            tick.more = true;
        }
        tick.more = tick.more || self.has_pending_work();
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
        if let Some(index) = self.queued_undo.iter().position(|(id, _)| *id == finished.id) {
            let (_, plan) = self.queued_undo.remove(index);
            if finished.undo.is_none() && finished.result.as_ref().is_ok_and(|report| report.canceled) {
                self.undo_log.push(plan);
                self.refresh_both();
                return Some(Outcome::Error("canceled".to_string()));
            }
        }
        {
            // Быстрый просмотр: содержимое того файла, что заказали. Если курсор
            // уже ушёл дальше — ответ устарел, и показывать его нельзя.
            if let Some(view) = finished.quick.clone() {
                if self.quick.on
                    && self.quick.requested.as_deref()
                        == finished.sources.first().map(PathBuf::as_path)
                {
                    match view {
                        Ok(view) => {
                            self.quick.view = Some(view);
                            self.quick.error = None;
                        }
                        Err(error) => {
                            self.quick.view = None;
                            self.quick.error = Some(error.code().to_string());
                        }
                    }
                }
                return Some(Outcome::Done);
            }
            // Эскизы: данные не менялись, отчёт не нужен — только кэш и `state`.
            // Отказ по одному файлу не валит пачку: он ложится в `thumbs.failed`.
            if !finished.thumbs.is_empty() {
                for (path, size, modified, result) in finished.thumbs.clone() {
                    self.thumbs_pending.remove(&path);
                    match result {
                        Ok(thumb) => {
                            self.thumbs_failed.remove(&path);
                            self.thumbs.insert(path, Stamp::new(size, modified), thumb);
                        }
                        Err(error) => {
                            self.thumbs_failed.insert(path, error.code().to_string());
                        }
                    }
                }
                // Следующая пачка: окно могло прокрутиться, пока считали.
                self.sync_thumbs();
                return Some(Outcome::Done);
            }
            // Поиск: данные не менялись, поэтому ни журнала отмены, ни `last_op`.
            // Итог — список попаданий; `cancelled` и `truncated` видны в `state`.
            if let Some(report) = finished.search.clone() {
                self.search.job = None;
                let items: Vec<String> = report.hits.iter().map(|hit| hit.line_text()).collect();
                let summary = report.summary();
                self.search.report = Some(report);
                if items.is_empty() {
                    let _ = self.dialog_open(Dialog::report("Поиск файлов", summary, None));
                    return Some(Outcome::Done);
                }
                self.pending_pick = Some(PickAction::SearchHit);
                let dialog = Dialog::pick(
                    "Результаты поиска",
                    items,
                    Some(summary),
                );
                return Some(self.dialog_open(dialog));
            }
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
            if let Some(digest) = finished.digest.clone() {
                let lines = digest.lines();
                self.last_checksums = Some(digest);
                let title = format!("CRC-суммы: файлов {}", lines.len());
                let _ = self.dialog_open(Dialog::report(&title, lines.join("\n"), None));
                return Some(Outcome::Done);
            }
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
            Cancel::NeverStarted(finished) => self.take_job_result(*finished).unwrap_or(Outcome::Done),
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
        let id = self.jobs.enqueue_undo(plan.clone());
        self.queued_undo.push((id, plan));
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
        // «Скрыть неактивную панель»: на экране остаётся одна — активная.
        let sides: Vec<Side> = if self.layout.hide_inactive {
            vec![self.active]
        } else {
            vec![Side::Left, Side::Right]
        };
        for &side in &sides {
            out.push_str(&self.header(side));
            out.push('\n');
        }
        for side in sides {
            out.push_str(&format!("---- {} ----\n", side.id()));
            out.push_str(&self.render_pane(side, sizes));
        }
        // «Панели одна над другой» — это раскладка окна; в тексте она видна
        // подписью, чтобы протокол не выдавал её за обычный вид.
        if self.layout.stacked {
            out.push_str("-- панели одна над другой --\n");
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
            // Текстовый экран — не окно: цветов в нём нет, а управляющие байты
            // ломали бы кадр. Цвета показывает окно (`Ctrl+Shift+A`), протокол
            // всегда отдаёт текст.
            let text = tn_core::highlight::strip_ansi(&row.text);
            if row.number.is_empty() {
                out.push_str(&text);
            } else {
                out.push_str(&format!("{}  {}", row.number, text));
            }
            out.push('\n');
        }
        if viewer.is_image() {
            out.push_str("-- картинка: показана в окне · Esc закрыть");
        } else {
            out.push_str(&format!(
                "-- строка {} из {} · Esc закрыть",
                viewer.scroll() + 1,
                viewer.line_count().max(1)
            ));
        }
        out.push('\n');
        out
    }

    /// Экран редактора (`F4`) для протокола: заголовок, строки, курсор.
    pub fn render_editor(&self) -> String {
        let Some(editor) = self.editor.as_ref() else {
            return "none\n".to_string();
        };
        let mut out = String::new();
        if let Some(title) = self.editor_title() {
            out.push_str(&title);
            out.push('\n');
        }
        let (row, col) = editor.cursor();
        let top = editor.window_top(self.viewer_rows_count());
        let error_line = editor.error_line();
        for (offset, line) in self.editor_rows().iter().enumerate() {
            let number = top + offset;
            let caret = if number == row { ">" } else { " " };
            // Маркер в gutter — на строке с ошибкой разбора, как в первой версии.
            let marker = if error_line == Some(number + 1) { "!" } else { " " };
            out.push_str(&format!("{caret}{marker}{}  {}\n", line.number, line.text));
        }
        let check = editor.check_label();
        if check.is_empty() {
            out.push_str(&format!("-- курсор {row}:{col} · F2 записать · Esc закрыть"));
        } else {
            out.push_str(&format!(
                "-- курсор {row}:{col} · {check} · F2 записать · Esc закрыть"
            ));
        }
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
        // «Краткий» — только имена: колонки размера и даты прячутся, даже если
        // протокол спросил `screen --sizes`. Флаг включает колонки только в
        // подробном режиме.
        let sizes = sizes && pane.view() == tn_core::pane::ViewMode::Detailed;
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
            view: pane.view(),
            marked_only: pane.marked_only(),
            rows: pane
                .rows()
                .iter()
                .enumerate()
                .map(|(index, entry)| RowSnapshot {
                    name: display_name(entry),
                    path: entry.path().display().to_string(),
                    thumb: self
                        .thumb_of(entry.path(), Stamp::new(entry.size(), entry.modified()))
                        .map(|thumb| thumb.label()),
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
        fn pane_json(pane: &Pane, tabs: &TabbedPane, active: bool, branch: bool) -> String {
            format!(
                "{{\"path\":\"{}\",\"cursor\":{},\"scroll\":{},\"rows\":{},\"filter\":\"{}\",\"sort\":\"{}\",\"ascending\":{},\"hidden\":{},\"branch\":{},\"view\":\"{}\",\"marked_only\":{},\"summary\":\"{}\",\"tabs\":{{\"count\":{},\"active\":{},\"locked\":{},\"partial\":{}}},\"history\":{{\"length\":{},\"index\":{}}},\"marks\":{{\"count\":{},\"bytes\":{}}},\"active\":{}}}",
                escape(&pane.location().display().to_string()),
                pane.cursor(),
                pane.scroll(),
                pane.rows().len(),
                escape(pane.filter()),
                pane.sort().key.id(),
                pane.sort().ascending,
                pane.show_hidden(),
                branch,
                pane.view().id(),
                pane.marked_only(),
                escape(&pane.summary()),
                tabs.count(),
                tabs.active_index(),
                tabs.active_lock() == 1,
                tabs.active_lock() == 2,
                pane.history().len(),
                pane.history_index(),
                pane.marked_count(),
                pane.marked_bytes(),
                active
            )
        }
        let dialog_state = match &self.dialog {
            Some(dialog) => format!(
                "{{\"kind\":\"{}\",\"title\":\"{}\",\"prompt\":\"{}\",\"text\":\"{}\",\"fields\":[{}],\"field\":{},\"choices\":[{}],\"selected\":\"{}\",\"context\":{}}}",
                dialog_kind_id(dialog.kind),
                escape(&dialog.title),
                escape(&dialog.prompt),
                escape(&dialog.text),
                // Поля формы (у массового переименования) — чтобы протокол видел
                // правило целиком, а не только активное поле.
                dialog
                    .pick_items()
                    .iter()
                    .map(|item| format!("\"{}\"", escape(item)))
                    .collect::<Vec<_>>()
                    .join(","),
                dialog.active_field(),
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
        let quick = match (&self.quick.view, &self.quick.error) {
            (Some(view), _) => format!(
                "{{\"on\":true,\"path\":\"{}\",\"kind\":\"{}\",\"note\":\"{}\",\"lines\":[{}]}}",
                escape(&view.path.display().to_string()),
                view.kind,
                escape(&view.note),
                view.lines
                    .iter()
                    .map(|line| format!("\"{}\"", escape(line)))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            (None, Some(error)) => format!(
                "{{\"on\":{},\"path\":{},\"kind\":\"error\",\"note\":\"{}\",\"lines\":[]}}",
                self.quick.on,
                match &self.quick.requested {
                    Some(path) => format!("\"{}\"", escape(&path.display().to_string())),
                    None => "null".to_string(),
                },
                escape(error)
            ),
            (None, None) => format!(
                "{{\"on\":{},\"path\":{},\"kind\":null,\"note\":\"\",\"lines\":[]}}",
                self.quick.on,
                match &self.quick.requested {
                    Some(path) => format!("\"{}\"", escape(&path.display().to_string())),
                    None => "null".to_string(),
                }
            ),
        };
        let thumbs = format!(
            "{{\"mode\":\"{}\",\"left\":\"{}\",\"right\":\"{}\",\"cached\":{},\"pending\":{},\"failed\":{},\"labels\":[{}],\"errors\":[{}]}}",
            self.pane(self.active).view().id(),
            self.pane(Side::Left).view().id(),
            self.pane(Side::Right).view().id(),
            self.thumbs.len(),
            self.thumbs_pending.len(),
            self.thumbs_failed.len(),
            self.thumbs_labels()
                .iter()
                .take(8)
                .map(|(path, label)| format!(
                    "{{\"path\":\"{}\",\"label\":\"{}\"}}",
                    escape(path),
                    escape(label)
                ))
                .collect::<Vec<_>>()
                .join(","),
            self.thumbs_failures()
                .iter()
                .take(8)
                .map(|(path, why)| format!(
                    "{{\"path\":\"{}\",\"error\":\"{}\"}}",
                    escape(path),
                    escape(why)
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        // Системный буфер отдельным блоком: `clipboard` — это файловые операции,
        // и смешивать их в одном JSON значило бы обещать не то.
        let system = format!(
            "{{\"clipboard\":{},\"terminal\":{}}}",
            match &self.last_clipboard {
                Some(text) => format!("\"{}\"", escape(text)),
                None => "null".to_string(),
            },
            match &self.terminal_program {
                Some(program) => format!("\"{}\"", escape(program)),
                None => "null".to_string(),
            }
        );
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
                "{{\"path\":\"{}\",\"lines\":{},\"scroll\":{},\"bytes\":{},\"binary\":{},\"truncated\":{},\"encoding\":\"{}\",\"line_ending\":\"{}\",\"query\":\"{}\",\"matches\":{},\"current\":{},\"hit\":{},\"ansi\":{},\"has_ansi\":{},\"markup\":{},\"raw\":{},\"external_change\":{},\"image\":{}}}",
                escape(&viewer.path().display().to_string()),
                viewer.line_count(),
                viewer.scroll(),
                viewer.bytes(),
                viewer.binary(),
                viewer.truncated(),
                viewer.encoding().label(),
                viewer.line_ending().label(),
                escape(viewer.query()),
                viewer.matches(),
                match viewer.current_match() {
                    Some(current) => current.to_string(),
                    None => "null".to_string(),
                },
                match viewer.hit() {
                    Some(hit) => hit.to_string(),
                    None => "null".to_string(),
                },
                viewer.ansi(),
                viewer.has_ansi(),
                viewer.has_markup(),
                viewer.raw(),
                viewer.external_change,
                match viewer.image_info() {
                    Some(info) => format!("\"{}\"", info.label()),
                    None => "null".to_string(),
                }
            ),
            None => "null".to_string(),
        };
        let editor_state = match &self.editor {
            Some(editor) => {
                let (row, col) = editor.cursor();
                let check = match editor.check() {
                    tn_core::check::CheckStatus::Unsupported => "null".to_string(),
                    tn_core::check::CheckStatus::Valid(kind) => {
                        format!("{{\"kind\":\"{}\",\"status\":\"valid\"}}", kind.id())
                    }
                    tn_core::check::CheckStatus::Invalid { kind, error } => format!(
                        "{{\"kind\":\"{}\",\"status\":\"invalid\",\"line\":{},\"column\":{},\"message\":\"{}\"}}",
                        kind.id(),
                        error.line,
                        error.column,
                        escape(&error.message)
                    ),
                };
                // Палитра — те же данные, что видит окно: цвет и число вхождений.
                let colors: Vec<String> = editor
                    .colors
                    .iter()
                    .map(|color| {
                        format!(
                            "{{\"hex\":\"{}\",\"count\":{}}}",
                            escape(&color.hex),
                            color.count()
                        )
                    })
                    .collect();
                format!(
                    "{{\"path\":\"{}\",\"lines\":{},\"scroll\":{},\"row\":{},\"col\":{},\"dirty\":{},\"encoding\":\"{}\",\"line_ending\":\"{}\",\"truncated\":{},\"check\":{},\"external_change\":{},\"read_only\":{},\"colors\":[{}]}}",
                    escape(&editor.path().display().to_string()),
                    editor.buffer().line_count(),
                    editor.scroll(),
                    row,
                    col,
                    editor.is_dirty(),
                    editor.encoding().label(),
                    editor.line_ending().label(),
                    editor.truncated(),
                    check,
                    editor.external_change,
                    editor.readonly,
                    colors.join(",")
                )
            }
            None => "null".to_string(),
        };
        let search_state = match &self.search.report {
            Some(report) => format!(
                "{{\"running\":{},\"root\":\"{}\",\"mask\":\"{}\",\"content\":\"{}\",\"subdirs\":{},\"hits\":{},\"scanned\":{},\"truncated\":{},\"cancelled\":{},\"failed\":{}}}",
                self.search.job.is_some(),
                escape(&self.search.root.display().to_string()),
                escape(&self.search.mask),
                escape(&self.search.content),
                self.search.subdirs,
                report.hits.len(),
                report.scanned,
                report.truncated,
                report.cancelled,
                report.failed.len()
            ),
            None => format!(
                "{{\"running\":{},\"root\":\"{}\",\"mask\":\"{}\",\"content\":\"{}\",\"subdirs\":{},\"hits\":0,\"scanned\":0,\"truncated\":false,\"cancelled\":false,\"failed\":0}}",
                self.search.job.is_some(),
                escape(&self.search.root.display().to_string()),
                escape(&self.search.mask),
                escape(&self.search.content),
                self.search.subdirs
            ),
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
            "{{\"active\":\"{}\",\"left\":{},\"right\":{},\"dialog\":{},\"menu\":{},\"palette\":{},\"keys\":{},\"clipboard\":{},\"system\":{},\"thumbs\":{},\"quick\":{},\"last_op\":{},\"undo\":{},\"jobs\":{},\"viewer\":{},\"editor\":{},\"search\":{},\"keys_config\":\"{}\",\"keys_note\":{},\"layout\":{{\"stacked\":{},\"hide_inactive\":{},\"equal\":{}}},\"sync\":{},\"watching\":{},\"excludes\":{},\"branch_selected\":{},\"favorites\":{},\"command_line\":{{\"text\":\"{}\",\"history\":{},\"output\":{}}},\"stats\":{{\"scans\":{},\"navigations\":{},\"entries\":{},\"errors\":{},\"stale\":{}}}}}",
            self.active.id(),
            pane_json(self.left.active(), &self.left, self.active == Side::Left, self.branch[0]),
            pane_json(self.right.active(), &self.right, self.active == Side::Right, self.branch[1]),
            dialog_state,
            menu_state,
            palette_state,
            keys_state,
            clipboard,
            system,
            thumbs,
            quick,
            last_op,
            undo,
            jobs,
            viewer_state,
            editor_state,
            search_state,
            escape(&self.keys_path.display().to_string()),
            match &self.keys_note {
                Some(note) => format!("\"{}\"", escape(note)),
                None => "null".to_string(),
            },
            self.layout.stacked,
            self.layout.hide_inactive,
            self.layout.equal,
            self.sync_dirs,
            self.watching,
            self.exclude_list,
            self.branch_selected,
            self.favorites.len(),
            escape(&self.command_line),
            self.command_history.len(),
            match &self.command_output {
                Some(output) => format!("\"{}\"", escape(output)),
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
    if let Some(error) = &report.error {
        return Outcome::Error(format!("{}: {error}; partial operation retained for undo", error.code()));
    }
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

/// Правило из полей формы: порядок полей задан `dialog::RENAME_FIELD_LABELS`.
fn rule_of(fields: &[String]) -> tn_fs::massrename::RenameRule {
    let at = |index: usize| fields.get(index).cloned().unwrap_or_default();
    let counter = match tn_fs::massrename::parse_counter(&at(4)) {
        tn_fs::massrename::CounterParse::Value(counter) => Some(counter),
        _ => None,
    };
    tn_fs::massrename::RenameRule {
        prefix: at(0),
        suffix: at(1),
        find: at(2),
        replace: at(3),
        counter,
    }
}

/// Сколько строк превью показывать до «ещё N» — как в диалоге первой версии.
const MASS_RENAME_PREVIEW: usize = 8;

/// Текст превью: что станет с именами и что мешает операции.
fn mass_rename_text(plan: &tn_fs::massrename::RenamePlan) -> String {
    use tn_fs::massrename::RenameStatus;
    if plan.items.is_empty() {
        return "Нечего переименовывать.".to_string();
    }
    let mut lines = Vec::new();
    for item in plan.items.iter().take(MASS_RENAME_PREVIEW) {
        let mark = match item.status {
            RenameStatus::Change => "→",
            RenameStatus::Unchanged => "=",
            RenameStatus::Invalid | RenameStatus::Duplicate | RenameStatus::Taken => "!",
        };
        lines.push(format!("{} {} {}", item.source.name, mark, item.to));
    }
    if plan.items.len() > MASS_RENAME_PREVIEW {
        lines.push(format!("… ещё {}", plan.items.len() - MASS_RENAME_PREVIEW));
    }
    lines.push(format!(
        "изменится: {} · занято или недопустимо: {}",
        plan.changes(),
        plan.blocked()
    ));
    if plan.is_blocked() {
        lines.push("Есть занятые имена: так переименовать нельзя.".to_string());
    }
    lines.join("\n")
}

/// Строки окна свойств: по одной на строку окна, без пустых.
///
/// Права и атрибуты показываются только там, где они есть: на Linux нет атрибутов
/// Windows, на Windows — `rwx`. Пустая строка «атрибуты: —» врала бы.
fn properties_text(props: &tn_fs::properties::FileProperties) -> String {
    use tn_fs::properties::{FileKind, FileProperties};
    let kind = match props.kind {
        FileKind::File => "файл",
        FileKind::Directory => "каталог",
        FileKind::Symlink => "символическая ссылка",
        FileKind::Other => "другое",
    };
    let mut lines = vec![
        format!("путь: {}", props.path.display()),
        format!("тип: {kind}"),
        format!("размер: {} ({} байт)", human_size(props.size), props.size),
    ];
    let time = |value: Option<std::time::SystemTime>| {
        value.map(format_time).unwrap_or_else(|| "—".to_string())
    };
    lines.push(format!("изменён: {}", time(props.modified)));
    lines.push(format!("создан: {}", time(props.created)));
    lines.push(format!("открыт: {}", time(props.accessed)));
    if props.readonly {
        lines.push("только для чтения: да".to_string());
    }
    if let Some(mode) = props.unix_mode {
        lines.push(format!("права: {:04o}", mode & 0o7777));
    }
    if let Some(attributes) = props.attributes {
        lines.push(format!("атрибуты Windows: 0x{attributes:08X}"));
    }
    if let Some(target) = props.link_target.as_deref() {
        lines.push(format!("ссылка на: {}", target.display()));
    }
    let _ = FileProperties::is_symlink;
    lines.join("\n")
}

/// Размер части из строки: `700K`, `2M`, `1024` — байты, килобайты, мегабайты.
fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let (digits, factor) = match text.chars().last()? {
        'K' | 'k' => (&text[..text.len() - 1], 1024u64),
        'M' | 'm' => (&text[..text.len() - 1], 1024 * 1024),
        'G' | 'g' => (&text[..text.len() - 1], 1024 * 1024 * 1024),
        _ => (text, 1),
    };
    let value: u64 = digits.trim().parse().ok()?;
    (value > 0).then_some(value * factor)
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
    /// Пункт делает работу. Других в меню не выбирают: подписи плана помечены
    /// `✗` и остаются снаружи выбора (`menu::MenuEntry::Missing`).
    Command(Command),
}

impl MenuItem {
    /// Команда, которую пункт означает, независимо от готовности.
    pub fn command(self) -> Command {
        match self {
            MenuItem::Command(command) => command,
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
        DialogKind::Properties => "properties",
        DialogKind::ColorReplace => "color-replace",
        DialogKind::Report => "report",
        DialogKind::Split => "split",
        DialogKind::Pick => "pick",
        DialogKind::Path => "path",
        DialogKind::Attributes => "attributes",
        DialogKind::Search => "search",
        DialogKind::MassRename => "mass-rename",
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

    // ---- Перенос возможностей редактора из первой версии (F4) ------------

    fn shell_with_editor(name: &str, contents: &[u8]) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        let path = dir.join("edit.txt");
        std::fs::write(&path, contents).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
        (shell, path)
    }

    #[test]
    fn read_only_refuses_f2_and_line_endings_but_still_reloads() {
        let (mut shell, path) = shell_with_editor("readonly", b"one\ntwo\n");
        assert!(!shell.editor_read_only());
        assert!(matches!(shell.editor_set_read_only(true), Outcome::Done));
        shell.editor_type("X");
        assert_eq!(shell.editor_save(), Outcome::Error("read-only".to_string()));
        assert_eq!(
            shell.editor_toggle_line_ending(),
            Outcome::Error("read-only".to_string())
        );
        assert_eq!(
            std::fs::read(&path).expect("файл цел"),
            b"one\ntwo\n",
            "режим «только чтение» ничего не записал"
        );
        // Перечитывание — не правка: оно разрешено и снимает грязь.
        assert!(matches!(shell.editor_reload_force(), Outcome::Done));
        assert!(!shell.editor().map(|editor| editor.is_dirty()).unwrap_or(true));
    }

    #[test]
    fn switching_encoding_needs_a_clean_buffer_and_redecodes_the_same_bytes() {
        // «Привет» в Windows-1251: без смены кодировки это не текст, а мусор.
        let (mut shell, _path) = shell_with_editor("encoding", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
        assert!(matches!(shell.editor_set_encoding("Windows-1251"), Outcome::Done));
        let text = shell.editor().map(|editor| editor.buffer().text()).unwrap_or_default();
        assert_eq!(text, "Привет");
        assert_eq!(
            shell.editor().map(|editor| editor.encoding().label()),
            Some("Windows-1251")
        );

        // Грязный буфер: текст уже не те байты, перекодировать нечего.
        shell.editor_type("!");
        assert!(matches!(
            shell.editor_set_encoding("UTF-8"),
            Outcome::Error(ref message) if message.starts_with("encoding-locked")
        ));
        assert_eq!(
            shell.editor().map(|editor| editor.encoding().label()),
            Some("Windows-1251"),
            "отказ не меняет кодировку"
        );
    }

    #[test]
    fn a_save_refuses_a_file_changed_on_disk_and_overwrite_wins_when_asked() {
        let (mut shell, path) = shell_with_editor("conflict", b"mine\n");
        shell.editor_type("!");
        std::fs::write(&path, b"theirs\n").expect("правка снаружи");
        assert_eq!(
            shell.editor_save(),
            Outcome::Error("changed-on-disk".to_string())
        );
        assert_eq!(std::fs::read(&path).expect("файл"), b"theirs\n", "чужое не затёрто");
        // Сознательная перезапись — единственный путь поверх чужого изменения.
        assert!(matches!(shell.editor_overwrite(), Outcome::Done));
        assert_eq!(std::fs::read(&path).expect("файл"), b"!mine\n");
        assert!(!shell.editor().map(|editor| editor.is_dirty()).unwrap_or(true));
    }

    #[test]
    fn reload_refuses_a_dirty_buffer_and_force_replaces_it() {
        let (mut shell, path) = shell_with_editor("reload", b"old\n");
        shell.editor_type("draft");
        assert!(matches!(
            shell.editor_reload(),
            Outcome::Error(ref message) if message.starts_with("unsaved")
        ));
        assert_eq!(
            shell.editor().map(|editor| editor.buffer().text()).unwrap_or_default(),
            "draftold\n",
            "черновик на месте после отказа"
        );
        std::fs::write(&path, b"fresh\n").expect("правка снаружи");
        assert!(matches!(shell.editor_reload_force(), Outcome::Done));
        assert_eq!(
            shell.editor().map(|editor| editor.buffer().text()).unwrap_or_default(),
            "fresh\n"
        );
    }

    #[test]
    fn goto_line_is_one_based_and_keeps_the_cursor_inside_the_file() {
        let (mut shell, _path) = shell_with_editor("goto", b"a\nb\nc\n");
        assert!(matches!(shell.editor_goto_line(3), Outcome::Done));
        assert_eq!(shell.editor().map(|editor| editor.cursor()), Some((2, 0)));
        assert!(matches!(
            shell.editor_goto_line(0),
            Outcome::Error(ref message) if message.starts_with("line-out-of-range")
        ));
        assert!(matches!(
            shell.editor_goto_line(99),
            Outcome::Error(ref message) if message.starts_with("line-out-of-range")
        ));
        assert_eq!(shell.editor().map(|editor| editor.cursor()), Some((2, 0)), "отказ не двигает каретку");
    }

    #[test]
    fn ignore_external_change_hides_the_banner_once_and_keeps_the_buffer() {
        let (mut shell, path) = shell_with_editor("ignore", b"mine\n");
        shell.editor_type("!");
        std::fs::write(&path, b"theirs\n").expect("правка снаружи");
        assert!(shell.watch_editor_now(), "правка снаружи видна");
        assert!(shell.editor_external_change());
        assert!(matches!(shell.editor_ignore_external_change(), Outcome::Done));
        assert!(!shell.watch_editor_now(), "принятую метку не показываем второй раз");
        assert_eq!(
            shell.editor().map(|editor| editor.buffer().text()).unwrap_or_default(),
            "!mine\n",
            "буфер остался наш"
        );
        // Баннер скрыт, но `F2` всё равно откажет: чужое не затирается молча.
        assert_eq!(
            shell.editor_save(),
            Outcome::Error("changed-on-disk".to_string())
        );
    }

    #[test]
    fn line_endings_switch_marks_dirty_and_survives_a_save() {
        let (mut shell, path) = shell_with_editor("eol", b"one\ntwo\n");
        assert_eq!(
            shell.editor().map(|editor| editor.line_ending()),
            Some(tn_fs::LineEnding::Lf)
        );
        assert!(matches!(shell.editor_toggle_line_ending(), Outcome::Done));
        assert_eq!(
            shell.editor().map(|editor| editor.line_ending()),
            Some(tn_fs::LineEnding::Crlf)
        );
        assert!(
            shell.editor().map(|editor| editor.is_dirty()).unwrap_or(false),
            "смена концов строк — изменение файла"
        );
        assert!(matches!(shell.editor_save(), Outcome::Done));
        let written = std::fs::read(&path).expect("файл");
        assert_eq!(written, b"one\r\ntwo\r\n");
        // Неизвестное имя — отказ, а не «ближайшее похожее».
        assert!(matches!(
            shell.editor_set_line_ending("CR"),
            Outcome::Error(ref message) if message.starts_with("unknown-line-ending")
        ));
    }

    // ---- Перенос возможностей просмотра из первой версии (F3) -------------

    fn shell_with_viewer(name: &str, contents: &[u8]) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        let path = dir.join("view.txt");
        std::fs::write(&path, contents).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        (shell, path)
    }

    /// Файл из `lines` строк: окно просмотра прокручивается только когда строк
    /// заведомо больше, чем влезает в экран.
    fn numbered(lines: usize) -> Vec<u8> {
        (1..=lines)
            .map(|number| format!("line {number}\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn the_viewer_notices_a_change_made_on_disk_and_reloads_in_place() {
        let (mut shell, path) = shell_with_viewer("view-watch", &numbered(60));
        assert!(!shell.watch_viewer_now(), "сразу после чтения изменений нет");
        std::fs::write(&path, numbered(61)).expect("правка снаружи");
        assert!(shell.watch_viewer_now(), "правка снаружи видна");
        assert!(shell.viewer_external_change());
        // F5: перечитываем, место чтения сохраняется.
        assert!(matches!(shell.viewer_goto_line(40), Outcome::Done));
        let before = shell.viewer().map(|viewer| viewer.scroll());
        assert!(matches!(shell.viewer_reload(), Outcome::Done));
        assert_eq!(
            shell.viewer().map(|viewer| viewer.line_count()),
            Some(61),
            "перечитали новый файл"
        );
        assert_eq!(shell.viewer().map(|viewer| viewer.scroll()), before, "место чтения не потеряно");
        assert!(!shell.viewer_external_change(), "после перечитывания флага нет");
    }

    #[test]
    fn ansi_colors_are_on_for_a_colored_log_and_off_after_the_toggle() {
        let (mut shell, _path) =
            shell_with_viewer("view-ansi", b"\x1b[31mERROR\x1b[0m ok\nplain\n");
        assert!(shell.viewer_has_ansi(), "в файле есть последовательности");
        assert!(shell.viewer_ansi_enabled(), "автоопределение включает цвета");
        let colored = shell.viewer_rows().first().map(|row| row.text.clone());
        assert!(
            colored.as_deref().is_some_and(|text| text.contains('\u{1b}')),
            "цвета отдаются как есть: {colored:?}"
        );
        assert!(matches!(shell.viewer_toggle_ansi(), Outcome::Done));
        assert!(!shell.viewer_ansi_enabled());
        let plain = shell.viewer_rows().first().map(|row| row.text.clone());
        assert_eq!(plain.as_deref(), Some("ERROR ok"), "последовательности вырезаны");
        // Явная установка — та же дверь, что у протокола и кнопки окна.
        assert!(matches!(shell.viewer_set_ansi(true), Outcome::Done));
        assert!(shell.viewer_ansi_enabled());
    }

    #[test]
    fn a_plain_file_does_not_claim_to_have_ansi() {
        let (shell, _path) = shell_with_viewer("view-plain", b"just text\n");
        assert!(!shell.viewer_has_ansi());
        assert!(!shell.viewer_ansi_enabled());
    }

    #[test]
    fn viewer_goto_line_is_one_based_and_keeps_scroll_inside_the_file() {
        let (mut shell, _path) = shell_with_viewer("view-goto", &numbered(60));
        // Целевая строка встаёт в середину окна, поэтому далёкая строка
        // обязательно сдвигает окно, а отказ его не трогает.
        assert!(matches!(shell.viewer_goto_line(40), Outcome::Done));
        let scrolled = shell.viewer().map(|viewer| viewer.scroll()).unwrap_or(0);
        assert!(scrolled > 0, "окно уехало к строке 40");
        assert!(
            scrolled <= 39,
            "строка 40 попала в видимую часть: scroll={scrolled}"
        );
        assert!(matches!(
            shell.viewer_goto_line(0),
            Outcome::Error(ref message) if message.starts_with("line-out-of-range")
        ));
        assert!(matches!(
            shell.viewer_goto_line(99),
            Outcome::Error(ref message) if message.starts_with("line-out-of-range")
        ));
        assert_eq!(shell.viewer().map(|viewer| viewer.scroll()), Some(scrolled), "отказ не двигает окно");
    }

        #[test]
    fn a_menu_item_without_a_function_cannot_be_chosen() {
        // В меню есть подписи плана с `✗` (`menu::MenuEntry::Missing`). Выбрать
        // такую нельзя: `menu_items` — единственный список того, что придёт в
        // `Enter`, и в нём обязаны быть ровно выбираемые строки раздела.
        for (index, section) in menu::SECTIONS.iter().enumerate() {
            let lines: Vec<menu::MenuLine> = menu::render_view(&KeyMap::default_map(), index, usize::MAX)
                .into_iter()
                .filter(|line| !line.header)
                .collect();
            let selectable = lines
                .iter()
                .filter(|line| line.selectable && !line.title.is_empty())
                .count();
            assert_eq!(
                menu_items(index).len(),
                selectable,
                "раздел «{}»: выбираемых строк и пунктов разное число",
                section.title
            );
            for line in lines.iter().filter(|line| line.missing) {
                assert!(
                    !menu_items(index)
                        .iter()
                        .any(|item| menu::title(item.command()) == line.title.as_str()),
                    "пункт с крестиком попал в выбор: {}",
                    line.title
                );
            }
        }
    }

#[test]
    fn comparing_directories_lists_only_the_differences_and_refuses_one_directory() {
        let dir = work_dir("compare");
        let left = dir.join("left");
        let right = dir.join("right");
        std::fs::create_dir_all(&left).expect("левая");
        std::fs::create_dir_all(&right).expect("правая");
        std::fs::write(left.join("same.txt"), b"x").expect("файл");
        std::fs::write(right.join("same.txt"), b"x").expect("файл");
        std::fs::write(left.join("only-left.txt"), b"x").expect("файл");
        std::fs::write(right.join("only-right.txt"), b"longer").expect("файл");

        let mut shell =
            Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
        // Разные каталоги: отчёт собирается, одинаковые строки скрыты флагом.
        // Отчёт открывается диалогом: `Question` с заголовком сравнения.
        assert!(matches!(
            shell.compare_directories(false, true),
            Outcome::Question(_)
        ));
        // Тело отчёта лежит в `prompt`: `text` — это поле ввода, у отчёта оно пустое.
        let body = shell
            .dialog()
            .map(|dialog| dialog.prompt.clone())
            .expect("отчёт открыт");
        assert!(body.contains("only-left.txt"), "{body}");
        assert!(body.contains("only-right.txt"), "{body}");
        assert!(!body.contains("same.txt"), "одинаковые скрыты: {body}");
        // Один каталог на обеих панелях — не сравнение, а честная ошибка.
        shell.dispatch_switch(Side::Right);
        let left_dir = shell.pane(Side::Left).location().to_path_buf();
        shell.request_scan(Side::Right, &left_dir, true, false);
        shell.settle_scans();
        assert_eq!(
            shell.compare_directories(false, false),
            Outcome::Error("same-directory".to_string())
        );
    }

    #[test]
    fn the_selection_survives_a_round_trip_through_the_file() {
        let dir = work_dir("selection");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        // Отмечено два из трёх: третий обязан остаться неотмеченным.
        assert!(matches!(shell.mark_mask("a.txt"), Outcome::Done));
        assert!(matches!(shell.mark_mask("c.txt"), Outcome::Done));
        assert!(matches!(shell.save_selection_file(false), Outcome::Done));
        let saved = std::fs::read_to_string(dir.join(SELECTION_FILE)).expect("файл выделения");
        assert!(saved.contains("a.txt") && saved.contains("c.txt"), "{saved}");
        assert!(!saved.contains("b.txt"), "{saved}");

        shell.pane_mut(Side::Left).clear_marks();
        assert_eq!(shell.pane(Side::Left).marked_count(), 0, "отметки сняты");
        assert!(matches!(shell.load_selection_file(), Outcome::Done));
        assert_eq!(
            shell.pane(Side::Left).marked_count(),
            2,
            "из файла вернулись обе отметки"
        );

        // ANSI-вариант: ASCII-безопасные пути и `\\r\\n` — и то же содержимое.
        assert!(matches!(shell.save_selection_file(true), Outcome::Error(_)));
        assert_eq!(std::fs::read_to_string(dir.join(SELECTION_FILE)).expect("unchanged"), saved);
        std::fs::remove_file(dir.join(SELECTION_FILE)).expect("explicitly remove old selection");
        assert!(matches!(shell.save_selection_file(true), Outcome::Done));
        let ansi = std::fs::read(dir.join(SELECTION_FILE)).expect("файл выделения");
        assert!(ansi.windows(2).any(|pair| pair == b"\r\n"), "переводы строк ANSI");
        assert!(ansi.iter().all(u8::is_ascii), "в ANSI-файле только ASCII");
    }

    #[test]
    fn the_command_line_runs_in_the_panel_directory_and_keeps_a_history() {
        let dir = work_dir("cmdline");
        std::fs::write(dir.join("marker.txt"), b"x").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        // Одна и та же проверка разными словами платформы: `ls` на Windows нет.
        let list = if cfg!(windows) {
            "dir marker.txt"
        } else {
            "ls marker.txt"
        };

        // Пустая строка — не команда: запускать нечего.
        assert_eq!(
            shell.command_line_exec(),
            Outcome::Error("command-line-empty".to_string())
        );
        shell.command_line_set(list);
        assert_eq!(shell.command_line(), list);
        assert!(matches!(shell.command_line_exec(), Outcome::Question(_)));
        let output = shell.command_output().unwrap_or_default();
        assert!(output.contains("marker.txt"), "команда шла в каталоге панели: {output}");
        assert_eq!(shell.command_history().len(), 1, "команда попала в историю");

        // Повтор не дублирует историю, а листание возвращает прошлую команду.
        shell.command_line_set(list);
        assert!(matches!(shell.command_line_exec(), Outcome::Question(_)));
        assert_eq!(shell.command_history().len(), 1, "дубль не копится");
        shell.command_line_set("");
        assert!(matches!(shell.command_line_step(-1), Outcome::Done));
        assert_eq!(shell.command_line(), list, "стрелка вверх дала историю");
        assert!(matches!(shell.command_line_clear(), Outcome::Done), "строка очищена");
        assert_eq!(shell.command_line(), "");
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

    /// `Ctrl+B` — ветка: в панели видны файлы вложенных каталогов, а `Backspace`
    /// из ветки выходит, не уезжая в родительский каталог.
    #[test]
    fn ctrl_b_shows_the_branch_and_backspace_leaves_it() {
        let dir = work_dir("branch");
        // Строка ветки — подпись пути от корня с `/` на любой платформе, а не
        // путь с разделителем ОС: так её и видит протокол.
        let inner = "sub/inner.txt".to_string();
        std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
        std::fs::write(dir.join("top.txt"), b"top").expect("файл");
        std::fs::write(dir.join("sub").join("inner.txt"), b"inner").expect("файл");

        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let names = |shell: &Shell| -> Vec<String> {
            shell
                .pane(Side::Left)
                .rows()
                .iter()
                .map(|entry| entry.display().to_string())
                .collect()
        };
        assert!(!names(&shell).contains(&inner));
        assert!(!shell.branch(Side::Left));

        assert_eq!(shell.press("ctrl-b"), Outcome::Done);
        shell.settle_scans();
        assert!(shell.branch(Side::Left), "режим включён");
        let after = names(&shell);
        assert!(after.contains(&"top.txt".to_string()), "{after:?}");
        assert!(after.contains(&inner), "{after:?}");
        // Каталог в ветке — не строка списка: он контейнер, а не элемент.
        assert!(!after.contains(&"sub".to_string()), "{after:?}");

        // Выход из ветки остаётся в том же каталоге: это режим, а не переход.
        assert_eq!(shell.press("backspace"), Outcome::Done);
        shell.settle_scans();
        assert!(!shell.branch(Side::Left), "режим выключен");
        assert_eq!(shell.pane(Side::Left).location(), dir);
        assert!(!names(&shell).contains(&inner));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Сводка панели видна снаружи (её показывает нижняя полоса) и считает
    /// отмеченное из всего — как в первой версии.
    #[test]
    fn the_pane_summary_is_visible_from_the_shell() {
        let dir = work_dir("summary");
        std::fs::write(dir.join("one.txt"), vec![b'x'; 2048]).expect("файл");
        std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let empty = shell.pane_summary(Side::Left);
        assert!(empty.starts_with("0 Б из 2 Кб"), "{empty}");
        assert!(empty.contains("файлов: 0 из 1"), "{empty}");
        assert!(empty.contains("папок: 0 из 1"), "{empty}");
        // Строки: `..`, каталог `sub`, файл — встаём на файл и отмечаем его.
        shell.press("down");
        shell.press("down");
        shell.press("insert"); // `Space` — размер каталога, отметка — `Insert`
        let marked = shell.pane_summary(Side::Left);
        assert!(marked.starts_with("2 Кб из 2 Кб"), "{marked}");
        assert!(marked.contains("файлов: 1 из 1"), "{marked}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Автопроверка JSON: на открытии видно, что документ цел; правка, ломающая
    /// документ, сразу подсвечивает строку, а `Ctrl+Z` возвращает «ошибок нет».
    #[test]
    fn the_editor_checks_json_on_open_and_after_every_change() {
        let dir = work_dir("check-json");
        let path = dir.join("data.json");
        std::fs::write(&path, b"{\n  \"a\": 1\n}\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done, "редактор открылся");
        assert_eq!(
            shell.editor_check().cloned(),
            Some(tn_core::check::CheckStatus::Valid(
                tn_core::check::CheckKind::Json
            )),
            "целый документ — ошибок нет"
        );

        // Лишняя скобка в начале: документ сломан, маркер стоит на первой строке.
        assert_eq!(shell.editor_type("{"), Outcome::Done);
        match shell.editor_check().cloned() {
            Some(tn_core::check::CheckStatus::Invalid { kind, error }) => {
                assert_eq!(kind.id(), "json");
                assert_eq!(error.line, 1, "{error:?}");
            }
            other => panic!("ожидалась ошибка, а пришло {other:?}"),
        }
        assert_eq!(shell.editor_error_line(), Some(1));
        assert!(shell
            .editor_check_label()
            .unwrap_or_default()
            .starts_with("JSON: строка 1"));

        // Отмена возвращает документ в целое состояние — и проверку тоже.
        assert_eq!(shell.press("ctrl-z"), Outcome::Done);
        assert_eq!(
            shell.editor_check().cloned(),
            Some(tn_core::check::CheckStatus::Valid(
                tn_core::check::CheckKind::Json
            ))
        );
        assert_eq!(shell.editor_error_line(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Битый документ, открытый с диска, показывает место ошибки без правок.
    #[test]
    fn a_broken_document_on_disk_shows_the_error_at_once() {
        let dir = work_dir("check-broken");
        let path = dir.join("data.json");
        std::fs::write(&path, b"{\n  \"a\": ,\n}\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        match shell.editor_check().cloned() {
            Some(tn_core::check::CheckStatus::Invalid { error, .. }) => {
                assert_eq!(error.line, 2, "ошибка на второй строке");
            }
            other => panic!("ожидалась ошибка, а пришло {other:?}"),
        }
        assert_eq!(shell.editor_error_line(), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Выделение по имени и по имени+расширению — команды меню «Выделение».
    #[test]
    fn marking_by_name_from_the_menu_takes_the_right_files() {
        let dir = work_dir("mark-name");
        for name in ["readme.txt", "readme.md", "other.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        std::fs::create_dir_all(dir.join("readme")).expect("каталог");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.pane_mut(Side::Left)
            .set_cursor_to_path(&dir.join("readme.txt"));

        assert_eq!(shell.dispatch(Command::MarkSameName), Outcome::Done);
        let mut names: Vec<String> = shell
            .pane(Side::Left)
            .marked()
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec!["readme.md", "readme.txt"], "каталог не в счёте");

        assert_eq!(shell.dispatch(Command::UnmarkSameName), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).marked_count(), 0);

        assert_eq!(shell.dispatch(Command::MarkSameNameExt), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).marked_count(), 1, "только .txt");
        assert_eq!(shell.dispatch(Command::UnmarkSameNameExt), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).marked_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Файл изменили снаружи: редактор говорит об этом до `F2`, а не после.
    #[test]
    fn the_editor_notices_a_change_made_on_disk() {
        let dir = work_dir("external");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"one\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        assert!(!shell.editor_external_change());

        std::fs::write(&path, b"one\ntwo\n").expect("правка снаружи");
        assert!(shell.watch_editor_now(), "изменение видно");
        assert!(shell.editor_external_change());
        assert!(
            shell.editor_title().unwrap_or_default().contains("изменён на диске"),
            "заголовок предупреждает: {:?}",
            shell.editor_title()
        );
        // Запись по-прежнему отказывает: чужую правку не затираем.
        assert_eq!(
            shell.editor_save(),
            Outcome::Error("changed-on-disk".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HEX-палитра: цвета файла, диалог замены и отмена одним шагом.
    #[test]
    fn the_editor_palette_replaces_a_color_everywhere_and_undo_brings_it_back() {
        let dir = work_dir("palette");
        let path = dir.join("style.css");
        std::fs::write(&path, b"a { color: #FF0000; }\nb { color: #FF0000; }\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);

        let colors = shell.editor_colors().to_vec();
        assert_eq!(colors.len(), 1, "один цвет: {colors:?}");
        assert_eq!(colors[0].hex, "#FF0000");
        assert_eq!(colors[0].count(), 2);

        // Палитра открывает диалог замены, поле — с текущим HEX.
        assert!(matches!(shell.editor_pick_color(0), Outcome::Question(_)));
        let dialog = shell.dialog().cloned().expect("диалог открыт");
        assert_eq!(dialog_kind_id(dialog.kind), "color-replace");
        assert_eq!(dialog.text, "#FF0000");
        // Поле открыто с выделением: набор заменяет старый HEX целиком.
        assert_eq!(shell.dialog_type("#00ff00"), Outcome::Done);
        assert_eq!(
            shell.dialog().map(|dialog| dialog.text.clone()),
            Some("#00ff00".to_string())
        );
        assert_eq!(shell.dialog_choose(tn_core::dialog::Choice::Ok), Outcome::Done);

        let text = shell.editor().expect("редактор").buffer().text();
        assert_eq!(text, "a { color: #00FF00; }\nb { color: #00FF00; }\n");
        assert_eq!(shell.editor_colors()[0].hex, "#00FF00");

        // Одно действие — одна отмена.
        assert_eq!(shell.press("ctrl-z"), Outcome::Done);
        assert_eq!(
            shell.editor().expect("редактор").buffer().text(),
            "a { color: #FF0000; }\nb { color: #FF0000; }\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_hex_is_refused_and_an_empty_palette_answers_honestly() {
        let dir = work_dir("palette-bad");
        let path = dir.join("style.css");
        std::fs::write(&path, b"a { color: #FF0000; }\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        assert_eq!(
            shell.editor_replace_color("#FF0000", "red"),
            Outcome::Error("not-a-hex-color".to_string())
        );
        assert_eq!(
            shell.editor_replace_color("#123456", "#00FF00"),
            Outcome::Error("no-such-color".to_string())
        );
        assert_eq!(
            shell.editor_pick_color(9),
            Outcome::Error("no-such-color".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TOML проверяется тем же путём, а чужое расширение не проверяется вовсе.
    #[test]
    fn the_toml_is_checked_and_a_plain_text_is_not() {
        let dir = work_dir("check-toml");
        std::fs::write(dir.join("a.toml"), b"[server]\nport = 8080\n").expect("файл");
        std::fs::write(dir.join("b.txt"), b"not structured\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();

        assert_eq!(shell.open_edit_path(&dir.join("a.toml")), Outcome::Done);
        assert_eq!(
            shell.editor_check().cloned(),
            Some(tn_core::check::CheckStatus::Valid(
                tn_core::check::CheckKind::Toml
            ))
        );
        // Ломаем документ набором: значение без правой части.
        shell.press("f2");
        assert_eq!(shell.open_edit_path(&dir.join("b.txt")), Outcome::Done);
        assert_eq!(
            shell.editor_check().cloned(),
            Some(tn_core::check::CheckStatus::Unsupported),
            "обычный текст не проверяется"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mass_rename_applies_the_plan_and_undo_returns_the_names() {
        // `Ctrl+M` целиком: форма, превью по модели, применение пар, `Ctrl+Z`.
        let dir = work_dir("mass-rename");
        for name in ["one.txt", "two.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.press("down");
        shell.press("down");
        assert!(
            matches!(shell.press("ctrl-m"), Outcome::Question(_)),
            "Ctrl+M открывает форму"
        );
        assert_eq!(shell.dialog().map(|dialog| dialog.active_field()), Some(0));
        assert!(matches!(shell.dialog_type("pre-"), Outcome::Done));
        // Превью считается моделью, а не вьюхой: имя и статус видны до `Enter`.
        let prompt = shell.dialog().map(|dialog| dialog.prompt.clone()).unwrap_or_default();
        assert!(prompt.contains("two.txt → pre-two.txt"), "{prompt}");
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert!(dir.join("pre-two.txt").is_file(), "файл переименован");
        assert!(!dir.join("two.txt").exists(), "старого имени нет");

        // Отмена — обычный `Ctrl+Z`: пара «источник → назначение» уже в журнале.
        // Отмена идёт очередью, как и любая операция: ждём её, а не гадаем.
        let undone = shell.press("ctrl-z");
        assert!(
            matches!(undone, Outcome::Done | Outcome::Queued(_)),
            "{undone:?}"
        );
        shell.wait_jobs(std::time::Duration::from_secs(5));
        shell.settle_scans();
        assert!(dir.join("two.txt").is_file(), "Ctrl+Z вернул имя");
        assert!(!dir.join("pre-two.txt").exists(), "нового имени нет");
    }

    #[test]
    fn mass_rename_form_moves_between_fields_with_tab_and_keeps_what_was_typed() {
        // `Tab` идёт по полям правила (а не по кнопкам), и набранное не теряется:
        // иначе «префикс + суффикс» пришлось бы вводить в два захода.
        use tn_core::dialog::Dialog;
        let mut dialog = Dialog::mass_rename(2);
        assert!(dialog.is_form());
        dialog.insert("pre-");
        dialog.step_field(1);
        assert_eq!(dialog.fields()[0], "pre-", "первое поле сохранилось");
        dialog.insert("-done");
        dialog.step_field(-1);
        assert_eq!(dialog.active_field(), 0);
        assert_eq!(dialog.fields()[1], "-done", "второе поле сохранилось");
        assert_eq!(dialog.text, "pre-", "вернулись в первое поле");
        dialog.step_field(-1);
        assert_eq!(dialog.active_field(), 4, "с нулевого поля назад — на последнее");
    }

    #[test]
    fn markdown_in_the_viewer_is_markup_and_not_plain_text() {
        // Перенос из первой версии: `.md` в `F3` разбирается как разметка, поэтому
        // заголовок, цитата и код получают свой тон, а обычный текст — нет.
        use tn_core::highlight::LineClass;
        let dir = work_dir("viewer-md");
        let file = dir.join("README.md");
        std::fs::write(
            &file,
            b"# Title\n\nplain text\n\n> quote\n\n```\ncode\n```\n\n---\n",
        )
        .expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        let classes: Vec<LineClass> = shell
            .viewer_rows()
            .iter()
            .map(|row| row.class)
            .collect();
        assert_eq!(classes.first(), Some(&LineClass::Heading(1)), "{classes:?}");
        assert!(
            classes.contains(&LineClass::Quote) && classes.contains(&LineClass::Code),
            "цитата и код видны: {classes:?}"
        );
        assert!(
            classes.contains(&LineClass::Plain),
            "обычный текст остаётся без тона: {classes:?}"
        );

        // Показ идёт по разметке: маркеры скрыты, номера строк — по файлу.
        let rows = shell.viewer().expect("просмотр открыт").rows(20);
        assert_eq!(rows[0].text, "Title", "решётка не показывается");
        assert_eq!(rows[2].text, "plain text");
        assert_eq!(rows[4].text, "│ quote", "цитата без `>`");
        assert_eq!(rows[7].text, "code");
        assert_eq!(rows[6].text, "", "ограда блока кода скрыта");
        assert_eq!(
            rows[0].runs.len(),
            1,
            "заголовок — один кусок, номер строки отдельно: {:?}",
            rows[0].runs
        );

        // Тот же файл без расширения `.md` — просто текст: разметка не угадывается.
        let plain = dir.join("notes.txt");
        std::fs::write(&plain, b"# Title\n").expect("файл");
        assert!(matches!(shell.open_view_path(&plain), Outcome::Done));
        assert!(
            shell
                .viewer_rows()
                .iter()
                .all(|row| row.class == LineClass::Plain),
            "разметка по содержимому не угадывается"
        );
        assert!(
            shell
                .viewer()
                .expect("просмотр открыт")
                .rows(5)
                .iter()
                .all(|row| row.runs.is_empty()),
            "у обычного текста разметки нет"
        );
    }

    #[test]
    fn raw_toggle_returns_the_markdown_source_without_losing_lines() {
        // Переключатель «Разметка / Исходник»: рендер скрывает маркеры, исходник
        // отдаёт строки как в файле — по ним же идут поиск и `F8`.
        let dir = work_dir("viewer-md-raw");
        let file = dir.join("README.md");
        std::fs::write(&file, b"# Title\n\nplain **text**\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        assert!(shell.viewer_has_markup(), "`.md` размечен");
        assert!(!shell.viewer_raw_enabled(), "по умолчанию — красивый рендер");
        assert_eq!(
            shell.viewer().expect("просмотр открыт").rows(20)[0].text,
            "Title",
            "маркер заголовка скрыт"
        );

        assert_eq!(shell.viewer_toggle_raw(), Outcome::Done);
        assert!(shell.viewer_raw_enabled(), "исходник включён");
        let raw = shell.viewer().expect("просмотр открыт").rows(20);
        assert_eq!(raw[0].text, "# Title", "исходник с маркером");
        assert_eq!(raw[2].text, "plain **text**", "инлайн не разобран");
        assert_eq!(
            shell.viewer().expect("просмотр открыт").raw_text(),
            "# Title\n\nplain **text**",
            "текст отдан без потерь"
        );
        assert_eq!(shell.viewer_search("**text**"), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр открыт").hit(), Some(3));

        // `F5` не должен молча вернуть рендер: выбор режима — наш, не файловый.
        assert_eq!(shell.viewer_reload(), Outcome::Done);
        assert!(shell.viewer_raw_enabled(), "перечитывание сохраняет исходник");
        assert_eq!(shell.viewer_toggle_raw(), Outcome::Done);
        assert!(!shell.viewer_raw_enabled());
    }

    #[test]
    fn raw_toggle_is_rejected_where_there_is_no_markup() {
        let dir = work_dir("viewer-plain-raw");
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"# not markdown by extension\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        assert!(!shell.viewer_has_markup());
        assert_eq!(
            shell.viewer_toggle_raw(),
            Outcome::Error("not-markdown".to_string())
        );
        assert!(!shell.viewer_raw_enabled());
    }

    #[test]
    fn reload_keeps_the_search_and_the_colour_choice() {
        // `F5` перечитывает файл, но состояние просмотра — наше, а не файловое:
        // выключенные цвета не включаются обратно, а найденное остаётся найдённым.
        let dir = work_dir("viewer-reload");
        let file = dir.join("ansi.log");
        let text: String = (1..=20)
            .map(|n| {
                if n == 7 {
                    format!("\u{1b}[31mneedle\u{1b}[0m {n}\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect();
        std::fs::write(&file, text.as_bytes()).expect("файл");

        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        assert!(shell.viewer_has_ansi(), "в файле есть escape-последовательности");
        assert!(shell.viewer_ansi_enabled(), "цвета есть — показываем их");

        assert_eq!(shell.viewer_set_ansi(false), Outcome::Done);
        assert_eq!(shell.viewer_search("needle"), Outcome::Done);
        assert_eq!(shell.viewer().expect("открыт").matches(), 1);

        assert_eq!(shell.viewer_reload(), Outcome::Done);
        assert!(
            !shell.viewer_ansi_enabled(),
            "выключенные цвета не включаются обратно после F5"
        );
        let viewer = shell.viewer().expect("открыт");
        assert_eq!(viewer.matches(), 1, "запрос переживает перечитывание");
        assert_eq!(viewer.current_match(), Some(1));
        assert!(
            shell
                .viewer_rows()
                .iter()
                .any(|row| row.text.contains("needle") && !row.text.contains('\u{1b}')),
            "файл перечитан и показывает текст без кодов: {:?}",
            shell.viewer_rows()
        );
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
        assert!(
            shell.viewer_rows()[0].text.ends_with("line 1"),
            "{:?}",
            shell.viewer_rows()
        );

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

        // Отдельное окно `F3` присылает свою высоту: видимых строк ровно
        // столько, и `End` достаёт до последней строки при меньшем окне.
        // Иначе прокрутка считала бы по главному окну и прятала конец файла.
        shell.set_viewer_rows(Some(5));
        assert_eq!(shell.viewer_rows().len(), 5);
        let _ = shell.dispatch(Command::CursorLast);
        let scroll = shell.viewer().expect("открыт").scroll();
        assert_eq!(scroll + 5, 30, "пять строк достают до конца файла");
        assert_eq!(shell.viewer_close(), Outcome::Done);
        assert!(
            shell.viewer_rows.is_none(),
            "вместе с просмотром сбрасывается и высота окна"
        );

        // Курсор панели за время просмотра не сдвинулся: просмотр — слой.
        assert_eq!(shell.pane(Side::Left).cursor(), cursor);
    }

    #[test]
    fn the_editor_saves_the_text_and_keeps_the_bytes_it_does_not_touch() {
        // Приёмка `F4`: файл открывается, правится, `F2` пишет его обратно той же
        // кодировкой и теми же концами строк — первая версия умела именно это,
        // и порченый перевод строки здесь был бы регрессом.
        let dir = work_dir("editor-save");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\r\ntwo\r\n").expect("файл");

        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        let editor = shell.editor().expect("редактор открыт");
        assert_eq!(editor.line_ending(), tn_fs::LineEnding::Crlf);
        assert!(!editor.is_dirty());

        assert_eq!(shell.editor_type("!"), Outcome::Done);
        assert!(shell.editor().expect("открыт").is_dirty(), "правка видна");
        assert_eq!(shell.editor_save(), Outcome::Done);
        assert!(!shell.editor().expect("открыт").is_dirty(), "после записи чисто");
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"!one\r\ntwo\r\n",
            "концы строк сохранены"
        );
    }

    #[test]
    fn the_editor_does_not_overwrite_a_file_changed_from_outside() {
        // Молча затереть чужую правку хуже, чем сказать о ней (`FS-SAFETY.md` §2).
        let dir = work_dir("editor-stamp");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        std::fs::write(&file, b"someone else").expect("правка снаружи");

        assert_eq!(shell.editor_type("mine"), Outcome::Done);
        assert_eq!(
            shell.editor_save(),
            Outcome::Error("changed-on-disk".to_string())
        );
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"someone else",
            "чужой текст на месте"
        );
    }

    #[test]
    fn a_dirty_editor_does_not_close_on_escape() {
        let dir = work_dir("editor-dirty");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        assert_eq!(shell.press("escape"), Outcome::Done, "чистый файл закрывается");
        assert!(shell.editor().is_none());

        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done, "буква набрана");
        assert_eq!(shell.editor_type(""), Outcome::Done);
        assert_eq!(
            shell.press("escape"),
            Outcome::Error("unsaved".to_string()),
            "с изменениями Esc не закрывает"
        );
        assert!(shell.editor().is_some());
        assert_eq!(shell.press("f2"), Outcome::Done, "F2 записывает");
        assert_eq!(shell.press("escape"), Outcome::Done, "и тогда закрывает");
        assert_eq!(std::fs::read(&file).expect("байты"), b"xone\n");
    }

    #[test]
    fn the_editor_scrolls_its_window_without_moving_the_caret() {
        // Колесо в `F4` двигает окно, а не каретку; любая клавиша возвращает
        // окно к каретке. Раньше окно вычислялось только из курсора, и такое
        // разделение было невозможно.
        let dir = work_dir("editor-scroll");
        let file = dir.join("note.txt");
        let text = (1..=40)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&file, text).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        // Открытие правки сбрасывает высоту от просмотра: окно сообщает свою.
        shell.set_viewer_rows(Some(5));

        assert_eq!(shell.editor_window_top(), 0);
        assert_eq!(shell.editor_scroll(5), Outcome::Done);
        assert_eq!(shell.editor_window_top(), 5, "окно уехало на пять строк");
        assert_eq!(
            shell.editor().expect("открыт").cursor(),
            (0, 0),
            "каретка осталась на месте"
        );
        assert_eq!(
            shell.editor_rows()[0].number.trim(),
            "6",
            "первая видимая строка — шестая"
        );

        assert_eq!(shell.editor_press("down"), Some(Outcome::Done));
        assert_eq!(
            shell.editor_window_top(),
            1,
            "клавиша подтянула окно к каретке"
        );

        // Клик: строка и колонка с нуля, колонка подрезается по длине строки.
        assert_eq!(shell.editor_set_cursor(20, 3), Outcome::Done);
        assert_eq!(shell.editor().expect("открыт").cursor(), (20, 3));
        assert!(shell.editor_window_top() <= 20);
        assert!(shell.editor_window_top() + 5 > 20);
        assert_eq!(shell.editor_set_cursor(39, 999), Outcome::Done);
        assert_eq!(shell.editor().expect("открыт").cursor(), (39, 7));
    }

    #[test]
    fn typing_in_the_editor_reaches_the_buffer_and_not_the_panel() {
        // Клавиши идут в буфер: каретка, Enter, Backspace, стрелки.
        let dir = work_dir("editor-keys");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"alpha\nbeta").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        assert_eq!(shell.press("end"), Outcome::Done);
        assert_eq!(shell.press("enter"), Outcome::Done);
        assert_eq!(shell.press("g"), Outcome::Done);
        let editor = shell.editor().expect("открыт");
        assert_eq!(editor.buffer().line(1), Some("g"), "Enter разделил строку");
        assert_eq!(editor.cursor(), (1, 1));

        assert_eq!(shell.press("backspace"), Outcome::Done);
        assert_eq!(shell.press("backspace"), Outcome::Done, "в начале строки — склейка");
        let editor = shell.editor().expect("открыт");
        assert_eq!(editor.buffer().line(0), Some("alpha"), "{:?}", editor.buffer().lines());
        // Курсор панели за это время не сдвинулся: редактор забирает ввод.
        assert_eq!(shell.pane(Side::Left).cursor(), 0);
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
            cursor_before_scan: None,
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
    /// Курсор на файл по имени — так тесты не зависят от порядка строк.
    fn cursor_to(shell: &mut Shell, name: &str) {
        let rows = shell.pane(Side::Left).rows().len();
        for row in 0..rows {
            if shell.pane(Side::Left).rows()[row].name().to_string_lossy() == name {
                // `set_cursor_row` считает строки с единицы, как `screen`.
                shell.set_cursor_row(row + 1);
                return;
            }
        }
        panic!("в панели нет строки {name}");
    }

    #[test]
    fn brief_and_detailed_views_change_what_thes_screen_shows() {
        // `Ctrl+F1`/`Ctrl+F2`: в кратком режиме колонок размера и даты нет,
        // и это видно в общем экране, а не только в поле модели.
        let dir = work_dir("view");
        std::fs::write(dir.join("big.bin"), vec![0u8; 4096]).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let detailed = shell.render_opts(true);
        assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
        assert!(
            detailed.contains("4096"),
            "в подробном режиме размер виден: {detailed}"
        );
        assert_eq!(shell.dispatch(Command::ViewBrief), Outcome::Done);
        let brief = shell.render_opts(true);
        assert_eq!(shell.pane(Side::Left).view().id(), "brief");
        let left_half = brief
            .split("---- right ----")
            .next()
            .expect("левая панель в экране");
        let narrow: Vec<&str> = left_half
            .lines()
            .filter(|line| line.contains("big.bin"))
            .collect();
        assert_eq!(narrow.len(), 1, "{brief}");
        assert!(!narrow[0].contains("4096"), "в кратком нет колонки размера: {narrow:?}");
        assert!(!narrow[0].contains("2026"), "и даты тоже нет: {narrow:?}");
        assert_eq!(shell.dispatch(Command::ViewDetailed), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marks_move_in_a_ring_and_nothing_marked_is_a_soft_error() {
        // `next_marked`/`previous_marked` — перенос через край: с последней
        // отмеченной на первую, и обратно. Без отметок — ошибка, не падение.
        let dir = work_dir("marks");
        for name in ["one.txt", "two.txt", "three.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(
            shell.dispatch(Command::NextMarked),
            Outcome::Error("nothing-marked".to_string())
        );
        shell.dispatch(Command::MarkFiles);
        let count = shell.pane(Side::Left).marked().len();
        assert_eq!(count, 3, "отмечены все файлы");
        cursor_to(&mut shell, "one.txt");
        shell.dispatch(Command::NextMarked);
        // Строки по имени: после «one.txt» идёт «three.txt», а не «two.txt».
        assert_eq!(shell.pane(Side::Left).cursor_entry().map(|entry| entry.name().to_string_lossy().to_string()).as_deref(), Some("three.txt"));
        shell.dispatch(Command::PreviousMarked);
        assert_eq!(shell.pane(Side::Left).cursor_entry().map(|entry| entry.name().to_string_lossy().to_string()).as_deref(), Some("one.txt"));
        shell.dispatch(Command::UnmarkFiles);
        assert_eq!(shell.pane(Side::Left).marked().len(), 0);
        shell.dispatch(Command::MarkFiles);
        shell.dispatch(Command::InvertFiles);
        assert_eq!(shell.pane(Side::Left).marked().len(), 0, "инверсия снимает всё");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_restore_selection_survives_a_move_away_and_back() {
        // «Сохранить выделение» / «Восстановить выделение»: набор помнится
        // путями, а не номерами строк, поэтому после ухода в подкаталог и
        // возврата отметки встают на те же файлы.
        let dir = work_dir("selection");
        std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
        for name in ["keep.txt", "skip.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "keep.txt");
        shell.press("insert");
        assert_eq!(shell.dispatch(Command::SaveSelection), Outcome::Done);
        assert_eq!(shell.saved_selection().len(), 1);
        shell.dispatch(Command::UnmarkFiles);
        assert_eq!(shell.pane(Side::Left).marked().len(), 0, "отметки сняты");
        assert_eq!(shell.dispatch(Command::RestoreSelection), Outcome::Done);
        let marks: Vec<String> = shell
            .pane(Side::Left)
            .marked()
            .iter()
            .map(|entry| entry.name().to_string_lossy().to_string())
            .collect();
        assert_eq!(marks, vec!["keep.txt".to_string()], "вернулась одна отметка");
        // Повторное восстановление при уже стоящей отметке — не «ничего не
        // вернулось»: набор на месте, и это успех.
        assert_eq!(shell.dispatch(Command::RestoreSelection), Outcome::Done);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Курсор на файл по имени на нужной панели: `Tab` переключает активную.
    fn cursor_to_side(shell: &mut Shell, side: Side, name: &str) {
        if shell.active() != side {
            shell.dispatch(Command::SwitchPane);
        }
        let position = shell
            .pane(side)
            .rows()
            .iter()
            .position(|entry| entry.name().to_string_lossy() == name)
            .unwrap_or_else(|| panic!("в панели нет строки {name}"));
        shell.set_cursor_row(position + 1);
    }

    #[test]
    fn compare_by_content_names_the_first_different_byte() {
        // «Сравнить по содержимому…»: файл под курсором левой панели против
        // файла под курсором правой. Итог — окно отчёта с номером байта.
        let dir = work_dir("cmp");
        let bytes = vec![9u8; 5000];
        std::fs::write(dir.join("a.bin"), &bytes).expect("файл");
        std::fs::write(dir.join("same.bin"), &bytes).expect("файл");
        let mut broken = bytes.clone();
        broken[4321] = 1;
        std::fs::write(dir.join("b.bin"), &broken).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();

        cursor_to_side(&mut shell, Side::Left, "a.bin");
        cursor_to_side(&mut shell, Side::Right, "same.bin");
        assert!(matches!(
            shell.dispatch(Command::CompareByContent),
            Outcome::Question(_)
        ));
        let body = shell.dialog().expect("окно отчёта").prompt.clone();
        assert!(body.contains("одинаковые"), "{body}");
        shell.dialog_choose(Choice::Ok);

        cursor_to_side(&mut shell, Side::Right, "b.bin");
        assert!(matches!(
            shell.dispatch(Command::CompareByContent),
            Outcome::Question(_)
        ));
        let body = shell.dialog().expect("окно отчёта").prompt.clone();
        assert!(body.contains("4321"), "номер байта в отчёте: {body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checksums_are_queued_and_land_in_a_report() {
        // «Посчитать CRC-суммы…» — работа в очереди, а не в потоке окна:
        // `Outcome::Queued`, потом отчёт в окне и в `last_checksums`.
        let dir = work_dir("digest");
        std::fs::write(dir.join("data.bin"), b"123456789").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "data.bin");
        let outcome = shell.dispatch(Command::ChecksumsCount);
        assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let report = shell.last_checksums().expect("отчёт посчитан").clone();
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].checksums.crc32, "CBF43926");
        let body = shell.dialog().expect("окно отчёта").prompt.clone();
        assert!(body.contains("data.bin"), "{body}");
        assert!(body.contains("CBF43926"), "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_and_join_run_from_the_dialog_and_restore_the_bytes() {
        // «Разбить файл…» — диалог размера; «Собрать файлы…» — часть под
        // курсором. Итог проверяется по байтам, а не по числу частей.
        let dir = work_dir("split");
        let payload: Vec<u8> = (0..1000u32).map(|index| (index % 251) as u8).collect();
        std::fs::write(dir.join("source.bin"), &payload).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "source.bin");
        assert!(matches!(shell.dispatch(Command::SplitFile), Outcome::Question(_)));
        let dialog = shell.dialog().expect("диалог размера");
        assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Split, "диалог узнаётся по виду");
        shell.dialog_select_all();
        shell.dialog_type("300");
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        shell.settle_scans();
        assert_eq!(shell.pane(Side::Left).rows().iter().filter(|entry| entry.name().to_string_lossy().starts_with("source.bin.")).count(), 4);
        // Собираем обратно в другой каталог.
        let back = work_dir("split-back");
        std::fs::remove_file(dir.join("source.bin")).expect("убрать оригинал");
        for part in std::fs::read_dir(&dir).expect("каталог").flatten() {
            let name = part.file_name().to_string_lossy().to_string();
            if name.starts_with("source.bin.") {
                std::fs::rename(part.path(), back.join(&name)).expect("часть");
            }
        }
        let mut shell = Shell::new(&back).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "source.bin.001");
        assert_eq!(shell.dispatch(Command::JoinFiles), Outcome::Done);
        let joined = std::fs::read(back.join("source.bin")).expect("собранный файл");
        assert_eq!(joined, payload, "байты совпали");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&back);
    }

    #[cfg(unix)]
    #[test]
    fn attributes_are_edited_from_the_dialog() {
        // «Изменить атрибуты…»: диалог с текущими правами, ввод `640` их меняет.
        let dir = work_dir("attrs");
        std::fs::write(dir.join("script.sh"), b"#!/bin/sh\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "script.sh");
        assert!(matches!(shell.dispatch(Command::Attributes), Outcome::Question(_)));
        let dialog = shell.dialog().expect("диалог прав");
        assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Attributes);
        assert!(dialog.text.contains('r'), "текущие права в поле: {}", dialog.text);
        shell.dialog_select_all();
        shell.dialog_type("640");
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        let mode = tn_fs::permissions(&dir.join("script.sh")).expect("права").octal();
        assert_eq!(mode, "640");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alt_mnemonics_open_the_named_section_not_the_numbered_one() {
        // Мнемоника — про имя раздела: разделы переставлялись (round 53–56), и
        // клавиша не должна открывать «то, что теперь на этом месте».
        let dir = work_dir("mnemonics");
        std::fs::write(dir.join("a.txt"), b"x").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");

        let expected = [
            (Command::MenuFiles, "files"),
            (Command::MenuMark, "mark"),
            (Command::MenuGo, "go"),
            (Command::MenuShow, "show"),
            (Command::MenuTabs, "tabs"),
            (Command::MenuConfig, "tools"),
            (Command::MenuTools, "tools_menu"),
            (Command::MenuOwn, "own"),
            (Command::MenuHelp, "help"),
        ];
        for (command, id) in expected {
            assert!(matches!(shell.dispatch(command), Outcome::Done), "{command:?}");
            let state = shell.menu().expect("меню открыто");
            assert_eq!(
                menu::SECTIONS[state.section].id,
                id,
                "{command:?} открыл не тот раздел"
            );
            // Мнемоника открывает меню с первого пункта — как `F9`.
            assert_eq!(state.item, 0, "{command:?}");
            shell.menu_close();
        }

        // Неизвестное имя — ошибка, а не «открыл первое, что нашлось».
        assert!(matches!(
            shell.menu_open_section("nosuch"),
            Outcome::Error(ref code) if code.starts_with("no-section")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_shortcut_lands_in_the_other_pane() {
        // «Создать ярлык…»: файл под курсором левой панели, ярлык — в каталоге
        // правой (в TC ярлык появляется у цели, когда панели смотрят в одно место).
        let left = work_dir("link-left");
        let right = work_dir("link-right");
        std::fs::write(left.join("report.txt"), b"x").expect("файл");
        let mut shell = Shell::new(&left).expect("оболочка");
        shell.settle_scans();
        shell.navigate(Side::Right, &right);
        shell.settle_scans();
        cursor_to(&mut shell, "report.txt");
        let outcome = shell.dispatch(Command::Shortcut);
        if cfg!(unix) {
            assert_eq!(outcome, Outcome::Done, "{outcome:?}");
            let link = right.join("report - ярлык.txt");
            assert!(link.symlink_metadata().is_ok(), "ярлык создан: {link:?}");
        } else {
            assert!(matches!(outcome, Outcome::Error(_)), "на Windows — отказ");
        }
        let _ = std::fs::remove_dir_all(&left);
        let _ = std::fs::remove_dir_all(&right);
    }

    #[test]
    fn an_image_opens_as_a_card_not_as_a_hex_dump() {
        // Просмотр картинки: формат и размеры по сигнатуре. Раньше PNG уходил в
        // hex-дамп, потому что распознавания картинок не было.
        let dir = work_dir("image");
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        std::fs::write(dir.join("shot.png"), &png).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "shot.png");
        assert_eq!(shell.dispatch(Command::View), Outcome::Done);
        let title = shell.viewer_title().expect("просмотр открыт");
        assert!(title.contains("PNG 640×480"), "{title}");
        let body = shell.render_viewer();
        assert!(!body.contains("00000000"), "не hex-дамп: {body}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn swap_panes_exchanges_the_active_tabs_and_the_all_variant_the_stacks() {
        // `Ctrl+U` меняет активные вкладки, `Ctrl+Shift+U` — панели целиком:
        // раньше обе команды делали одно и то же, и вкладки переезжали вместе
        // с историей, чего TC не делает.
        let left = work_dir("swap-left");
        let right = work_dir("swap-right");
        let deep = left.join("sub");
        std::fs::create_dir_all(&deep).expect("подкаталог");
        let mut shell = Shell::new(&left).expect("оболочка");
        shell.settle_scans();
        shell.navigate(Side::Right, &right);
        shell.settle_scans();
        shell.navigate(Side::Left, &deep);
        shell.settle_scans();

        assert_eq!(shell.dispatch(Command::SwapPanes), Outcome::Done);
        assert_eq!(
            shell.pane(Side::Left).location(),
            right.as_path(),
            "активная вкладка левой панели стала правой"
        );
        assert_eq!(
            shell.pane(Side::Right).location(),
            deep.as_path(),
            "и наоборот"
        );

        assert_eq!(shell.dispatch(Command::SwapPanesAll), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).location(), deep.as_path());
        assert_eq!(shell.pane(Side::Right).location(), right.as_path());
        let _ = std::fs::remove_dir_all(&left);
        let _ = std::fs::remove_dir_all(&right);
    }

    #[test]
    fn target_equals_source_and_open_in_side_name_the_same_folder() {
        // «Получатель = Источнику» и `Ctrl+←`/`Ctrl+→`: обе команды ведут панель
        // в каталог, который виден на другой. Проверяется путь, а не факт вызова.
        let left = work_dir("target-left");
        let right = work_dir("target-right");
        std::fs::create_dir_all(left.join("inner")).expect("подкаталог");
        std::fs::write(left.join("file.txt"), b"x").expect("файл");
        let mut shell = Shell::new(&left).expect("оболочка");
        shell.settle_scans();
        shell.navigate(Side::Right, &right);
        shell.settle_scans();

        assert_eq!(shell.dispatch(Command::TargetEqualsSource), Outcome::Done);
        assert_eq!(shell.pane(Side::Right).location(), left.as_path());

        // Курсор на подкаталоге `inner`: `Ctrl+→` открывает его справа.
        cursor_to(&mut shell, "inner");
        assert_eq!(shell.dispatch(Command::OpenInRight), Outcome::Done);
        assert_eq!(shell.pane(Side::Right).location(), left.join("inner"));
        let _ = std::fs::remove_dir_all(&left);
        let _ = std::fs::remove_dir_all(&right);
    }

    #[test]
    fn reverse_sort_turns_the_direction_without_changing_the_key() {
        // «В обратном порядке» — не новая сортировка, а перевёрнутое направление
        // текущей: первая строка списка меняется, ключ остаётся.
        let dir = work_dir("reverse");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), b"x").expect("файл");
        }
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let ascending = shell.pane(Side::Left).sort().ascending;
        let first = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .find(|entry| !entry.is_dir())
            .map(|entry| entry.name().to_string_lossy().to_string());
        assert_eq!(shell.dispatch(Command::ReverseSort), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).sort().ascending, !ascending);
        let after = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .find(|entry| !entry.is_dir())
            .map(|entry| entry.name().to_string_lossy().to_string());
        assert_ne!(first, after, "порядок перевернулся");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_folder_opens_in_a_new_tab_on_the_chosen_side() {
        // `Ctrl+↑` / `Ctrl+Shift+↑`: папка под курсором — новой вкладкой. Левая
        // панель получает вкладку у себя, правая — у себя, и обе показывают
        // ровно тот каталог, на котором стоял курсор.
        let dir = work_dir("tab-here");
        std::fs::create_dir_all(dir.join("inner")).expect("подкаталог");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        cursor_to(&mut shell, "inner");

        assert_eq!(shell.dispatch(Command::OpenTabHere), Outcome::Done);
        shell.settle_scans();
        assert_eq!(shell.tabs_count(Side::Left), 2, "вкладка появилась");
        assert_eq!(shell.pane(Side::Left).location(), dir.join("inner"));

        assert_eq!(shell.dispatch(Command::OpenTabHereOther), Outcome::Done);
        shell.settle_scans();
        assert_eq!(shell.tabs_count(Side::Right), 2, "вкладка на другой панели");
        assert_eq!(shell.pane(Side::Right).location(), dir.join("inner"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn layout_activation_and_hiding_are_state_not_decoration() {
        // «Панели одна над другой», «Скрыть неактивную панель», «Левая/Правая
        // панель»: всё это видно в `state` и в экране, а не только в окне.
        let dir = work_dir("layout");
        std::fs::write(dir.join("one.txt"), b"x").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();

        assert_eq!(shell.dispatch(Command::ActivateRight), Outcome::Done);
        assert_eq!(shell.active(), Side::Right);
        assert_eq!(shell.dispatch(Command::PanelsStacked), Outcome::Done);
        assert!(shell.layout().stacked, "панели друг под друга");
        assert!(shell.state_json().contains("\"stacked\":true"));

        assert_eq!(shell.dispatch(Command::HideInactivePane), Outcome::Done);
        let screen = shell.render();
        assert!(
            !screen.contains("---- left ----"),
            "неактивная панель скрыта: {screen}"
        );
        assert!(screen.contains("---- right ----"), "{screen}");
        assert_eq!(shell.dispatch(Command::ActivateLeft), Outcome::Done);
        assert!(
            !shell.render().contains("---- right ----"),
            "после переключения скрыта правая панель"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_locked_tab_does_not_move_and_a_partial_one_does_not_close() {
        // Блокировка вкладки — запрет переходов, частичная — запрет закрытия.
        let dir = work_dir("lock");
        std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.dispatch(Command::NewTab);
        assert_eq!(shell.tabs_count(Side::Left), 2, "вторая вкладка есть");

        assert_eq!(shell.dispatch(Command::LockTab), Outcome::Done);
        assert_eq!(
            shell.navigate(Side::Left, &dir.join("sub")),
            Outcome::Error("locked-tab".to_string())
        );
        assert_eq!(shell.dispatch(Command::LockTab), Outcome::Done, "сняли замок");
        assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);

        assert_eq!(shell.dispatch(Command::PartialLockTab), Outcome::Done);
        assert_eq!(shell.dispatch(Command::CloseTab), Outcome::Error("last-tab".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_favorites_and_chains_are_lists_you_can_pick_from() {
        // Список с выбором: `Enter` ведёт панель в выбранный каталог. Раньше
        // такого окна не было вовсе, и «История каталогов» была крестиком.
        let dir = work_dir("lists");
        std::fs::create_dir_all(dir.join("sub/deep")).expect("каталоги");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);
        shell.settle_scans();

        assert!(matches!(shell.dispatch(Command::HistoryList), Outcome::Question(_)));
        let items: Vec<String> = shell
            .dialog()
            .expect("список истории")
            .pick_items()
            .to_vec();
        assert!(
            items.iter().any(|item| Path::new(item)
                .file_name()
                .and_then(|name| name.to_str())
                == Some("sub")),
            "история помнит подкаталог: {items:?}"
        );
        // Первая строка списка — свежая: подкаталог. `Enter` возвращает туда.
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));

        // Цепочки навигации: предки каталога, от корня к нему.
        assert!(matches!(shell.dispatch(Command::NavChains), Outcome::Question(_)));
        let chains = shell.dialog().expect("цепочки").pick_items().to_vec();
        assert!(
            chains
                .last()
                .is_some_and(|last| Path::new(last).file_name().and_then(|name| name.to_str())
                    == Some("sub")),
            "{chains:?}"
        );

        // Избранное: первая строка добавляет текущий каталог.
        assert!(matches!(shell.dispatch(Command::Favorites), Outcome::Question(_)));
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(shell.favorites().len(), 1, "каталог в избранном");
        assert!(matches!(shell.dispatch(Command::Favorites), Outcome::Question(_)));
        assert_eq!(shell.dialog_pick_step(1), Outcome::Done);
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_the_path_and_switching_drives_lead_the_panel() {
        // «Редактировать путь в заголовке панели» — диалог с готовым путём.
        let dir = work_dir("editpath");
        std::fs::create_dir_all(dir.join("target")).expect("каталог");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(shell.dispatch(Command::EditPath), Outcome::Question(_)));
        let dialog = shell.dialog().expect("диалог пути");
        assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Path);
        assert_eq!(dialog.text, dir.display().to_string(), "путь уже набран");
        shell.dialog_select_all();
        shell.dialog_type(dir.join("target").to_str().unwrap_or_default());
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(shell.pane(Side::Left).location(), dir.join("target"));

        // Диски: список не пуст, и «следующий диск» не оставляет панель на месте,
        // если в системе есть куда идти.
        let drives = Shell::drives();
        assert!(!drives.is_empty(), "хотя бы корень");
        let before = shell.pane(Side::Left).location().to_path_buf();
        // Переход может и не случиться (точка монтирования недоступна) — тогда
        // команда честно отвечает ошибкой, а панель остаётся на месте.
        match shell.dispatch(Command::NextDrive) {
            Outcome::Done => assert_ne!(shell.pane(Side::Left).location(), before.as_path()),
            Outcome::Error(_) => assert_eq!(shell.pane(Side::Left).location(), before.as_path()),
            other => panic!("неожиданный исход: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_watch_filters_and_excludes_are_switches_that_do_something() {
        // Синхронная смена каталогов, слежение за каталогами, пресеты фильтра и
        // список исключений — четыре переключателя, и у каждого видимое следствие.
        let dir = work_dir("switches");
        std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
        std::fs::write(dir.join("photo.png"), b"x").expect("файл");
        std::fs::write(dir.join("note.txt"), b"x").expect("файл");
        std::fs::write(dir.join("draft.txt~"), b"x").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();

        // Синхронизация: правая панель идёт туда же, куда левая.
        assert_eq!(shell.dispatch(Command::SyncDirs), Outcome::Done);
        assert_eq!(shell.navigate(Side::Left, &dir.join("sub")), Outcome::Done);
        shell.settle_scans();
        assert_eq!(shell.pane(Side::Right).location(), dir.join("sub"));
        assert_eq!(shell.dispatch(Command::SyncDirs), Outcome::Done, "выключили");

        // Слежение: файл появился снаружи — опрос это видит.
        assert_eq!(shell.dispatch(Command::WatchDirs), Outcome::Done);
        std::fs::write(dir.join("sub/fresh.txt"), b"x").expect("файл");
        assert!(shell.poll_dirs(), "опрос заметил изменение");
        shell.settle_scans();
        assert!(
            shell
                .pane(Side::Left)
                .rows()
                .iter()
                .any(|entry| entry.name().to_string_lossy() == "fresh.txt"),
            "новый файл в панели"
        );

        // Возвращаемся в исходный каталог: пресеты проверяются на нём.
        assert_eq!(shell.navigate(Side::Left, &dir), Outcome::Done);
        shell.settle_scans();

        // Пресет «Изображения» и «Все файлы».
        shell.dispatch(Command::ViewDetailed);
        assert_eq!(shell.dispatch(Command::FilterImages), Outcome::Done);
        let names: Vec<String> = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.name().to_string_lossy().to_string())
            .collect();
        assert!(names.iter().any(|name| name == "photo.png"), "{names:?}");
        assert!(!names.iter().any(|name| name == "note.txt"), "{names:?}");
        assert_eq!(shell.dispatch(Command::FilterAll), Outcome::Done);

        // Список исключений: `draft.txt~` пропадает, остальные остаются.
        assert_eq!(shell.dispatch(Command::ExcludeList), Outcome::Done);
        let names: Vec<String> = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.name().to_string_lossy().to_string())
            .collect();
        assert!(!names.iter().any(|name| name == "draft.txt~"), "{names:?}");
        assert!(names.iter().any(|name| name == "note.txt"), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_branch_of_the_selection_shows_only_the_chosen_folders() {
        // «Показать все файлы без подкаталогов (в выделенном)»: в панель попадают
        // файлы отмеченных каталогов — и ничего сверх этого.
        let dir = work_dir("branch-selected");
        std::fs::create_dir_all(dir.join("keep")).expect("каталог");
        std::fs::create_dir_all(dir.join("skip")).expect("каталог");
        std::fs::write(dir.join("keep/inner.txt"), b"x").expect("файл");
        std::fs::write(dir.join("skip/other.txt"), b"x").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(
            shell.dispatch(Command::BranchSelected),
            Outcome::Error("nothing-marked".to_string()),
            "без отметок ветки нет"
        );
        cursor_to(&mut shell, "keep");
        shell.press("insert");
        assert_eq!(shell.dispatch(Command::BranchSelected), Outcome::Done);
        let names: Vec<String> = shell
            .pane(Side::Left)
            .rows()
            .iter()
            .map(|entry| entry.display().to_string())
            .collect();
        assert!(names.iter().any(|name| name.contains("inner.txt")), "{names:?}");
        assert!(!names.iter().any(|name| name.contains("other.txt")), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn counting_every_folder_queues_one_job_per_folder() {
        // «Подсчитать размеры всех подкаталогов»: задачи в очереди, а не в потоке окна.
        let dir = work_dir("sizes-all");
        for name in ["one", "two"] {
            std::fs::create_dir_all(dir.join(name)).expect("каталог");
            std::fs::write(dir.join(name).join("f.bin"), vec![0u8; 64]).expect("файл");
        }
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let outcome = shell.dispatch(Command::DirSizesAll);
        assert!(matches!(outcome, Outcome::Queued(_)), "{outcome:?}");
        shell.wait_jobs(std::time::Duration::from_secs(30));
        assert!(
            shell.measured_size(&dir.join("one")).is_some(),
            "размер каталога посчитан"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Поиск файлов `Alt+F7` ------------------------------------------

    fn search_shell(name: &str) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        std::fs::create_dir_all(dir.join("sub/deep")).expect("каталог");
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").expect("файл");
        std::fs::write(dir.join("c.txt"), "one\n// needle here\n").expect("файл");
        std::fs::write(dir.join("sub/b.rs"), "").expect("файл");
        std::fs::write(dir.join("sub/deep/y.txt"), "needle\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        (shell, dir)
    }

    #[test]
    fn search_by_mask_finds_subdirs_and_enter_jumps_to_file() {
        let (mut shell, dir) = search_shell("search-mask");
        assert!(matches!(
            shell.search_start("*.rs;*.toml", "", true),
            Outcome::Done
        ));
        shell.wait_jobs(std::time::Duration::from_secs(30));
        assert_eq!(
            shell.search_state().report.as_ref().map(|r| r.count()),
            Some(2),
            "маска видит и подкаталог: a.rs и sub/b.rs"
        );
        // Список попаданий — диалог `Pick`; Enter уводит к файлу в его каталог.
        let items = shell
            .dialog()
            .map(|dialog| dialog.pick_items().to_vec())
            .unwrap_or_default();
        let index = items
            .iter()
            // Отчёт поиска печатает путь как `Path::display`: на Windows это
            // `sub\b.rs`. Проверяем попадание, а не разделитель платформы.
            .position(|item| item.replace('\\', "/").ends_with("sub/b.rs"))
            .expect("попадание в подкаталоге есть в списке");
        for _ in 0..index {
            shell.dialog_pick_step(1);
        }
        assert!(matches!(shell.dialog_choose(Choice::Ok), Outcome::Done));
        assert_eq!(shell.pane(Side::Left).location(), dir.join("sub"));
        assert_eq!(
            shell.pane(Side::Left).rows()[shell.pane(Side::Left).cursor()]
                .path(),
            dir.join("sub/b.rs"),
            "курсор встал на найденный файл"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_shallow_stays_in_current_folder() {
        let (mut shell, dir) = search_shell("search-shallow");
        assert!(matches!(
            shell.search_start("*.rs", "", false),
            Outcome::Done
        ));
        shell.wait_jobs(std::time::Duration::from_secs(30));
        assert_eq!(
            shell.search_state().report.as_ref().map(|r| r.count()),
            Some(1),
            "без подкаталогов только a.rs"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_content_reports_line_and_text() {
        let (mut shell, dir) = search_shell("search-content");
        assert!(matches!(shell.search_start("", "needle", true), Outcome::Done));
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let report = shell.search_state().report.clone().expect("отчёт");
        assert_eq!(report.count(), 2, "c.txt и sub/deep/y.txt");
        let hit = report
            .hits
            .iter()
            .find(|hit| hit.path.ends_with("c.txt"))
            .expect("c.txt");
        assert_eq!(hit.line, Some(2), "номер строки считается с единицы");
        assert!(hit.line_text().contains(":2: // needle here"), "{}", hit.line_text());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_cancel_reports_cancelled_and_keeps_pane() {
        let (mut shell, dir) = search_shell("search-cancel");
        let before = shell.pane(Side::Left).cursor();
        // Пауза очереди делает тест детерминированным: задача ждёт, а не бежит.
        shell.pause_jobs();
        assert!(matches!(shell.search_start("*.rs", "", true), Outcome::Done));
        let _ = shell.search_cancel();
        shell.resume_jobs();
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let report = shell.search_state().report.clone().expect("отчёт");
        assert!(report.cancelled, "отмена видна в отчёте");
        assert_eq!(
            shell.pane(Side::Left).cursor(),
            before,
            "панель до Enter не меняется"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_form_opens_with_three_fields() {
        let (mut shell, dir) = search_shell("search-form");
        assert!(matches!(shell.search_open(), Outcome::Question(_)));
        let dialog = shell.dialog().expect("форма");
        assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Search);
        assert_eq!(
            dialog.field_labels(),
            tn_core::dialog::SEARCH_FIELD_LABELS,
            "маска, содержимое, подкаталоги"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Системный буфер обмена (`Инструменты`, десять пунктов TC) --------

    fn clipboard_shell(name: &str) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        std::fs::create_dir_all(dir.join("other")).expect("каталог второй панели");
        std::fs::write(dir.join("a.txt"), "a\n").expect("файл");
        std::fs::write(dir.join("b.txt"), "b\n").expect("файл");
        let shell = Shell::new_at(&dir, &dir.join("other"))
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        let mut shell = shell;
        shell.settle_scans();
        (shell, dir)
    }

    #[test]
    fn clipboard_without_implementation_refuses_instead_of_staying_silent() {
        // Приёмка карточки: без системного буфера — `no-clipboard`, а не тишина.
        let dir = work_dir("clipboard-null");
        std::fs::write(dir.join("a.txt"), "a").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.pane_mut(Side::Left).set_cursor_to_path(&dir.join("a.txt"));
        assert_eq!(
            shell.dispatch(Command::ClipboardNames),
            Outcome::Error("no-clipboard".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_names_paths_and_unc_copy_selected_rows() {
        let (mut shell, dir) = clipboard_shell("clipboard-names");
        shell.pane_mut(Side::Left).set_cursor_to_path(&dir.join("a.txt"));
        assert!(matches!(
            shell.dispatch(Command::ClipboardNames),
            Outcome::Done
        ));
        assert_eq!(shell.last_clipboard(), Some("a.txt"));

        // Отметки главнее курсора: две строки — две строки текста.
        shell.pane_mut(Side::Left).toggle_mark_path(&dir.join("a.txt"));
        shell.pane_mut(Side::Left).toggle_mark_path(&dir.join("b.txt"));
        assert!(matches!(
            shell.dispatch(Command::ClipboardNamesPaths),
            Outcome::Done
        ));
        let text = shell.last_clipboard().unwrap_or_default().to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with("a.txt") && lines[0].starts_with(&dir.display().to_string()));

        // UNC — тот же путь; на Windows с префиксом `\\?\`.
        assert!(matches!(
            shell.dispatch(Command::ClipboardNamesUnc),
            Outcome::Done
        ));
        let unc = shell.last_clipboard().unwrap_or_default().to_string();
        assert!(unc.contains("a.txt"), "{unc}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_target_path_is_the_second_pane() {
        // Приёмка карточки: «путь получателя» — каталог **второй** панели.
        let (mut shell, dir) = clipboard_shell("clipboard-target");
        assert!(matches!(
            shell.dispatch(Command::ClipboardTargetPath),
            Outcome::Done
        ));
        assert_eq!(
            shell.last_clipboard(),
            Some(dir.join("other").display().to_string().as_str()),
            "получатель — вторая панель, не активная"
        );
        assert!(matches!(
            shell.dispatch(Command::ClipboardSourcePath),
            Outcome::Done
        ));
        assert_eq!(
            shell.last_clipboard(),
            Some(dir.display().to_string().as_str())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn columns_copy_has_name_size_and_date_separated_by_tabs() {
        let (mut shell, dir) = clipboard_shell("columns-copy");
        shell.pane_mut(Side::Left).set_cursor_to_path(&dir.join("a.txt"));
        assert!(matches!(
            shell.dispatch(Command::ColumnsCopy),
            Outcome::Done
        ));
        let text = shell.last_clipboard().unwrap_or_default().to_string();
        assert_eq!(text.split('\t').count(), 3, "три колонки: {text}");
        assert!(text.starts_with("a.txt\t"), "{text}");

        // Полные пути: первая колонка — путь, а не имя.
        assert!(matches!(
            shell.dispatch(Command::ColumnsCopyPaths),
            Outcome::Done
        ));
        let text = shell.last_clipboard().unwrap_or_default().to_string();
        assert!(text.starts_with(&dir.display().to_string()), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn columns_save_ansi_writes_crlf_and_ascii_only() {
        // Приёмка карточки: ANSI-файл — `\r\n` и байтов >127 нет.
        let (mut shell, dir) = clipboard_shell("columns-ansi");
        std::fs::write(dir.join("файл.txt"), "x").expect("файл с не-ASCII именем");
        // Перечитать панель: новый файл появился уже после первого чтения.
        shell.refresh_both();
        shell.settle_scans();
        shell
            .pane_mut(Side::Left)
            .set_cursor_to_path(&dir.join("файл.txt"));
        assert!(matches!(
            shell.dispatch(Command::ColumnsSaveAnsi),
            Outcome::Done
        ));
        let bytes = std::fs::read(dir.join(COLUMNS_FILE_ANSI)).expect("файл колонок");
        assert!(bytes.iter().all(|byte| *byte <= 127), "только ASCII");
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\r').count(), 1);
        let text = String::from_utf8(bytes).expect("ascii — валидный UTF-8");
        assert!(text.contains("????.txt"), "не-ASCII заменён: {text}");
        assert!(text.ends_with("\r\n"), "перевод строки `\\r\\n`: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Эскизы и быстрый просмотр `Ctrl+Q` -----------------------------

    fn picture(path: &Path) {
        let mut image = image::RgbImage::new(40, 20);
        for (x, _y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x % 256) as u8, 90, 200]);
        }
        image.save_with_format(path, image::ImageFormat::Png).expect("png");
    }

    fn media_shell(name: &str) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        picture(&dir.join("wide.png"));
        picture(&dir.join("tall.png"));
        std::fs::write(dir.join("note.txt"), "первая строка\nвторая строка\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        (shell, dir)
    }

    #[test]
    fn thumbnails_view_loads_real_miniatures_and_names_refusals() {
        // `Ctrl+Shift+F1`: миниатюры считает поток задач, отказ виден в `state`.
        let (mut shell, dir) = media_shell("thumbs-view");
        assert!(matches!(
            shell.dispatch(Command::ViewThumbnails),
            Outcome::Done
        ));
        assert_eq!(
            shell.pane(Side::Left).view().id(),
            "thumbnails",
            "режим вида панели"
        );
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let labels = shell.thumbs_labels();
        let names: Vec<&str> = labels.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(labels.len(), 2, "две картинки: {labels:?}");
        assert!(names.iter().any(|path| path.ends_with("wide.png")));
        assert!(labels[0].1.starts_with("PNG 40×20"), "{}", labels[0].1);
        let failed = shell.thumbs_failures();
        assert_eq!(failed.len(), 1, "текст — не картинка: {failed:?}");
        assert!(
            failed[0].0.ends_with("note.txt") && failed[0].1 == "unsupported",
            "{failed:?}"
        );
        // Повторное нажатие возвращает подробный вид.
        assert!(matches!(
            shell.dispatch(Command::ViewThumbnails),
            Outcome::Done
        ));
        assert_eq!(shell.pane(Side::Left).view().id(), "detailed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnails_refresh_re_reads_selected_rows() {
        let (mut shell, dir) = media_shell("thumbs-refresh");
        shell.dispatch(Command::ViewThumbnails);
        shell.wait_jobs(std::time::Duration::from_secs(30));
        assert_eq!(shell.thumbs_labels().len(), 2);
        // «Обновить выбранные эскизы»: кэш отмеченных забыт и заказан заново.
        shell.pane_mut(Side::Left).toggle_mark_path(&dir.join("wide.png"));
        assert!(matches!(
            shell.dispatch(Command::ThumbsRefresh),
            Outcome::Done
        ));
        shell.wait_jobs(std::time::Duration::from_secs(30));
        assert_eq!(shell.thumbs_labels().len(), 2, "миниатюра вернулась в кэш");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_view_shows_text_and_follows_the_cursor() {
        let (mut shell, dir) = media_shell("quick-text");
        shell
            .pane_mut(Side::Left)
            .set_cursor_to_path(&dir.join("note.txt"));
        assert!(matches!(shell.dispatch(Command::QuickView), Outcome::Done));
        assert!(shell.quick_is_on());
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let view = shell.quick_view().expect("содержимое").clone();
        assert_eq!(view.kind, "text");
        assert_eq!(view.lines[0], "первая строка");

        // Курсор сдвинулся — просмотр идёт за ним.
        shell
            .pane_mut(Side::Left)
            .set_cursor_to_path(&dir.join("wide.png"));
        shell.settle_scans();
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let view = shell.quick_view().expect("содержимое").clone();
        assert_eq!(view.kind, "image", "картинка — карточкой");
        assert!(view.note.starts_with("PNG 40×20"), "{}", view.note);

        // `Ctrl+Q` второй раз — просмотр закрыт и ничего не держит.
        assert!(matches!(shell.dispatch(Command::QuickView), Outcome::Done));
        assert!(!shell.quick_is_on());
        assert!(shell.quick_view().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_view_of_a_binary_file_is_hex_not_a_refusal() {
        let dir = work_dir("quick-hex");
        let path = dir.join("data.bin");
        std::fs::write(&path, [0u8, 1, 2, b'A']).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.pane_mut(Side::Left).set_cursor_to_path(&path);
        shell.quick_set(true);
        shell.wait_jobs(std::time::Duration::from_secs(30));
        let view = shell.quick_view().expect("содержимое").clone();
        assert_eq!(view.kind, "hex");
        assert!(view.lines[0].contains("00 01 02 41"), "{}", view.lines[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_menu_thins_the_list_and_keeps_the_journal_whole() {
        // `Alt+↓` — список мест, `Alt+Shift+↓` — журнал без прореживания.
        let dir = work_dir("history-menu");
        let inner = dir.join("inner");
        std::fs::create_dir_all(inner.join("deep")).expect("каталоги");
        let sibling = dir.join("sibling");
        std::fs::create_dir_all(&sibling).expect("сосед");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        shell.navigate(Side::Left, &inner);
        shell.settle_scans();
        shell.navigate(Side::Left, &inner.join("deep"));
        shell.settle_scans();
        // Соседний каталог: предок внутри него не лежит, поэтому в коротком
        // списке он остаётся — иначе список схлопнулся бы до одной строки.
        shell.navigate(Side::Left, &sibling);
        shell.settle_scans();

        let short = shell.history_items(false);
        assert_eq!(short[0], format!("* {}", sibling.display()), "{short:?}");
        assert_eq!(short.len(), 2, "сосед и глубокий каталог: {short:?}");
        // Родитель в коротком списке не нужен: мы уже внутри него.
        assert!(
            !short.iter().any(|item| item.ends_with(&format!("{}", inner.display()))),
            "предок выброшен из короткого списка: {short:?}"
        );

        let full = shell.history_items(true);
        assert!(full.len() > short.len(), "журнал целиком длиннее: {full:?}");
        assert!(
            full.iter().any(|item| item.ends_with(&format!("{}", inner.display()))),
            "в журнале предок остался: {full:?}"
        );

        // Цифра в списке — сразу переход на эту строку, как в TC.
        assert!(matches!(
            shell.dispatch(Command::HistoryList),
            Outcome::Question(_)
        ));
        let items = shell.dialog().expect("список").pick_items().to_vec();
        assert!(items.len() >= 2, "{items:?}");
        let target = items[1].clone();
        let target = target.strip_prefix("* ").unwrap_or(target.as_str()).to_string();
        assert!(matches!(shell.dialog_pick_number("2"), Outcome::Done));
        assert!(shell.dialog().is_none(), "выбор цифрой закрывает список");
        assert_eq!(
            shell.pane(Side::Left).location().display().to_string(),
            target,
            "ушли на строку 2"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_list_is_empty_off_the_record() {
        // Свежая панель: в истории только она сама, меню показывает одну строку.
        let dir = work_dir("history-one");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let items = shell.history_items(false);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(items[0].starts_with("* "), "текущий каталог помечен: {items:?}");
    }

    #[test]
    fn a_picture_in_the_viewer_is_a_card_not_a_hex_dump() {
        // `F3` на картинке: заголовок с форматом, карточка, и никакого hex.
        let dir = work_dir("viewer-image");
        let path = dir.join("pic.png");
        picture(&path);
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        let viewer = shell.viewer().expect("просмотр");
        assert!(viewer.is_image());
        assert_eq!(viewer.line_count(), 6, "строки карточки, а не hex по размеру");
        let rows = shell.viewer_rows();
        assert_eq!(rows.len(), 6, "{rows:?}");
        assert!(rows[0].text.contains("PNG"), "{}", rows[0].text);
        assert!(
            rows.iter().any(|row| row.text.contains("окно рисует файл")),
            "{rows:?}"
        );
        let screen = shell.render_viewer();
        assert!(screen.contains("-- картинка: показана в окне"), "{screen}");
        let state = shell.state_json();
        assert!(state.contains("\"image\":\"PNG 40×20\""), "{state}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_busy_file_is_checked_before_the_operation_starts() {
        // На Unix занятости не видно — проверка молчит и не мешает операции;
        // на Windows она отказывает до первого изменения (`FS-SAFETY.md` §6).
        let dir = work_dir("busy");
        let source = dir.join("note.txt");
        std::fs::write(&source, "x").expect("файл");
        let target = dir.join("dest");
        std::fs::create_dir_all(&target).expect("каталог");
        assert_eq!(tn_fs::busy_note(&source), None);
        assert!(tn_fs::ops::refuse_busy(std::slice::from_ref(&source)).is_ok());
        let report = tn_fs::ops::copy(
            std::slice::from_ref(&source),
            &target,
            tn_fs::ConflictPolicy::Ask,
            &tn_fs::CancelToken::new(),
        )
        .expect("копия");
        assert_eq!(report.files, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn alt_f2_moves_the_right_pane_and_leaves_the_left_alone() {
        // `Alt+F1`/`Alt+F2` выбирают диск для своей панели, а не для активной.
        let dir = work_dir("drives-side");
        let left = dir.join("left");
        let right = dir.join("right");
        let other = dir.join("other");
        for path in [&left, &right, &other] {
            std::fs::create_dir_all(path).expect("каталог");
        }
        let mut shell = Shell::new(&left).expect("оболочка");
        shell.settle_scans();
        shell.navigate(Side::Right, &right);
        shell.settle_scans();
        assert_eq!(shell.active(), Side::Left, "активна левая панель");

        let items = vec![other.display().to_string()];
        assert!(matches!(
            shell.open_pick_for(Side::Right, "Выбор диска", items),
            Outcome::Question(_)
        ));
        assert!(matches!(shell.dialog_accept(), Outcome::Done));
        assert_eq!(
            shell.pane(Side::Right).location(),
            other.as_path(),
            "правая панель ушла на выбранный путь"
        );
        assert_eq!(
            shell.pane(Side::Left).location(),
            left.as_path(),
            "левая панель не двинулась"
        );
        assert_eq!(shell.active(), Side::Left, "активная панель не сменилась");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_drive_list_marks_the_current_drive() {
        // Текущий диск помечен `* `: иначе список одинаков для обеих панелей.
        let dir = work_dir("drives-mark");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let drives = Shell::drives();
        assert!(!drives.is_empty());
        let outcome = shell.open_drives(Side::Left);
        assert!(matches!(outcome, Outcome::Question(_)), "{outcome:?}");
        let items = shell.dialog().expect("список").pick_items().to_vec();
        assert_eq!(items.len(), drives.len(), "{items:?}");
        let marked: Vec<&String> = items.iter().filter(|item| item.starts_with("* ")).collect();
        assert_eq!(marked.len(), 1, "помечен ровно один диск: {items:?}");
        // Подпись диска, в котором стоит панель, — та самая, что в списке.
        let current = tn_fs::root_of(shell.pane(Side::Left).location(), &drives)
            .map(|index| tn_fs::drive_label(&drives[index]));
        assert_eq!(Some(marked[0].trim_start_matches("* ").to_string()), current);
        shell.dialog_cancel();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drive_that_disappeared_is_an_error_not_a_blank_pane() {
        // Диск отключился между списком и выбором — честная ошибка.
        let dir = work_dir("drives-gone");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        let ghost = dir.join("ghost");
        let items = vec![ghost.display().to_string()];
        assert!(matches!(
            shell.open_pick_for(Side::Left, "Выбор диска", items),
            Outcome::Question(_)
        ));
        match shell.dialog_accept() {
            Outcome::Error(message) => assert!(message.starts_with("no-drive:"), "{message}"),
            other => panic!("ожидалась ошибка, пришло {other:?}"),
        }
        assert_eq!(shell.pane(Side::Left).location(), dir.as_path());
        let _ = std::fs::remove_dir_all(&dir);
    }
}



