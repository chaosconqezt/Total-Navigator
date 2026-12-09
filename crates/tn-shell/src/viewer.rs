//! Просмотр `F3`: модель окна и методы оболочки, которые его открывают и ведут.
//!
//! Здесь `Viewer`, `ViewerRow`, `ViewerData`, открытие окна, прокрутка и горизонтальный
//! сдвиг, поиск, ANSI и разметка, перечитывание при внешней правке и `render_viewer`.
//! Данные и поведение — одни: отрисовки (`tn-ui`, `tn-tui`) только читают собранное
//! здесь (I16). Общее с правкой — в `TextWindow` (`textwindow.rs`) и `TextScreen`
//! (`textscreen.rs`); своё у просмотра: hex-дамп, карточка картинки, классы лога, ANSI,
//! оглавление и `tail -f`. Файл — часть `tn-shell`: `use super::*` даёт ядро оболочки.

use super::*;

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

/// Prefix sums of visual rows for the current Markdown layout.
struct MarkdownLayout {
    cols: usize,
    wrap: bool,
    /// `starts[i]` is the visual index of source line i; the last entry is the total.
    starts: Vec<usize>,
}

/// Открытый просмотр файла.
/// Текст читает `tn_fs::read_text_file` (кодировка, концы строк, предел), тон строк —
/// `tn_core::highlight`, двоичный файл — hex-дамп `tn_core::preview` через `PagedFile`.
/// Вьюха только рисует.
pub struct Viewer {
    /// Общее с правкой: путь, окно, поиск, кодировка, концы строк.
    window: TextWindow,
    lines: Vec<String>,
    classes: Vec<tn_core::highlight::LineClass>,
    /// Разбор `.md`: показ берёт из него готовую строку, исходник остаётся в `lines`.
    markup: Option<Vec<tn_core::markdown::MarkdownLine>>,
    /// Visible fragment of `fragment_line` at the top, in visual rows.
    fragment_line: usize,
    top_fragment: usize,
    markdown_layout: std::cell::RefCell<Option<MarkdownLayout>>,
    /// Показывать исходник вместо разметки: переключатель «Разметка / Исходник».
    raw: bool,
    bytes: u64,
    binary: bool,
    /// Картинка: формат и размеры по сигнатуре (перенос `fm-fs/preview.rs`).
    image: Option<tn_fs::ImageInfo>,
    /// Двоичный файл: окно читается байтами, а не строками.
    paged: Option<tn_fs::PagedFile>,
    /// На какой строке (с нуля) остановился `F8`: повтор ищет за ней, `Shift+F8` — перед ней.
    /// Сбрасывается вместе с окном: `F5` и смена вида строят новый `Viewer` (`F3-22`).
    last_problem: Option<usize>,
    /// Метка файла на момент чтения: по ней видно правку снаружи.
    stamp: Option<tn_fs::FileStamp>,
    /// Вид показа — выбор человека из «Вида» (`1`…`5`), см. [`ViewerMode`].
    mode: ViewerMode,
    /// Заканчивался ли текст переводом строки (строки в `lines` его не хранят).
    trailing_newline: bool,
    /// Файл изменили снаружи после чтения — окно показывает это, а не молчит.
    pub(super) external_change: bool,
    /// Показывать ANSI-цвета. `false` — escape-последовательности вырезаны,
    /// текст читается как текст; `true` — строка отдаётся как есть, чтобы
    /// окно раскрасило её `parse_ansi`.
    ansi: bool,
    /// Человек трогал переключатель: автоопределение больше не вмешивается.
    ansi_touched: bool,
    /// В файле вообще есть ANSI-последовательности.
    has_ansi: bool,
    /// Сдвиг по горизонтали в знаках, когда перенос выключен (`Alt+←`/`Alt+→`).
    /// Без него длинная строка уходит за правый край и её конец не достать.
    /// Сколько знаков в самой длинной строке — предел сдвига. Считается один раз на
    /// открытие: раньше перебирался весь файл на каждое `Alt+←`/`Alt+→` (аудит, проход 2).
    /// Строки после открытия не меняются — `F5` строит новый `Viewer`.
    widest: usize,
    /// Текстовый курсор (`F6`, как в Lister): каретка стоит в тексте, стрелки двигают её.
    cursor: bool,
    /// Где стоит каретка: `(строка, колонка)` в символах показанного текста.
    caret: (usize, usize),
    /// Якорь выделения: `Shift` ставит его при первом движении и держит, пока не отпустят.
    anchor: Option<(usize, usize)>,
    /// Исходный диапазон клика для обратной протяжки целыми словами/строками.
    pointer_origin: Option<((usize, usize), (usize, usize))>,
    /// Справка вместо файла (`F1`): строки собраны в памяти, диска нет.
    /// `F5` собирает её заново, `Ctrl+N`/`Ctrl+P` и follow честно отказывают.
    builtin: Option<tn_core::help::Sheet>,
    /// Статистика документа — считается один раз при открытии, не в кадре.
    stats: tn_core::stats::TextStats,
    /// Оглавление разметки: заголовки с номерами строк файла.
    headings: Vec<tn_core::markdown::Heading>,
}

/// Имя кодировки из меню и протокола. Внешний `None` — такого имени нет; внутренний — «авто».
/// Иначе подпись `tn_fs` (`Windows-1251`, `KOI8-R`, `UTF-16 LE`) без учёта регистра, дефисов,
/// подчёркиваний и пробелов: `windows1251`, `koi8r`, `utf16le` понимаются тоже.
pub(crate) fn parse_encoding_choice(name: &str) -> Option<Option<tn_fs::TextEncoding>> {
    let squash = |text: &str| -> String {
        text.chars()
            .filter(|c| !matches!(c, '-' | '_' | ' '))
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let wanted = squash(name);
    if wanted == "auto" {
        return Some(None);
    }
    tn_fs::TextEncoding::ALL
        .into_iter()
        .find(|encoding| squash(encoding.label()) == wanted)
        .map(Some)
}

/// Вид показа — режимы Lister «Вид → 1…5». `Auto` — как определила модель (текст, hex или
/// картинка); остальные форсируют вид для любого файла. Живёт в открытом просмотре: `F5` и смена
/// режима его держат, новый файл (`F3`, `Ctrl+N`) открывается снова в авто — как в Lister.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerMode {
    Auto,
    /// «Только текст»: байты читаются как текст, даже если файл двоичный.
    Text,
    /// «Двоичный (фиксированная длина строки)»: строки по 64 печатных знака, без смещений.
    Binary,
    /// «Шестнадцатеричный»: hex-дамп любого файла.
    Hex,
    /// «Графика»: только для картинки, иначе честный отказ.
    Image,
    /// «HTML (без показа тегов)»: текст без тегов (`tn_core::html`).
    Html,
}

/// Куски `runs` для диапазона знаков `[start, end)` одной строки: перенос режет
/// строку на части, и стили разметки обязаны доехать до своей части.
fn slice_runs(
    runs: &[tn_core::markdown::Run],
    start: usize,
    end: usize,
) -> Vec<tn_core::markdown::Run> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for run in runs {
        let run_end = pos + run.text.chars().count();
        let lo = start.max(pos);
        let hi = end.min(run_end);
        if lo < hi {
            out.push(tn_core::markdown::Run {
                text: run.text.chars().skip(lo - pos).take(hi - lo).collect(),
                style: run.style,
            });
        }
        pos = run_end;
    }
    out
}

impl ViewerMode {
    /// Имя для меню (`mode hex`), протокола и `state`.
    pub fn id(self) -> &'static str {
        match self {
            ViewerMode::Auto => "auto",
            ViewerMode::Text => "text",
            ViewerMode::Binary => "binary",
            ViewerMode::Hex => "hex",
            ViewerMode::Image => "image",
            ViewerMode::Html => "html",
        }
    }

    /// Подпись по-русски — в «Наше → Режим» и в футере.
    pub fn label(self) -> &'static str {
        match self {
            ViewerMode::Auto => "авто",
            ViewerMode::Text => "текст",
            ViewerMode::Binary => "двоичный",
            ViewerMode::Hex => "hex",
            ViewerMode::Image => "картинка",
            ViewerMode::Html => "html",
        }
    }

    /// Имя режима без регистра и дефисов; `None` — такого режима нет.
    pub fn parse(name: &str) -> Option<ViewerMode> {
        let wanted: String = name
            .chars()
            .filter(|c| !matches!(c, '-' | '_' | ' '))
            .flat_map(|c| c.to_lowercase())
            .collect();
        [
            ViewerMode::Auto,
            ViewerMode::Text,
            ViewerMode::Binary,
            ViewerMode::Hex,
            ViewerMode::Image,
            ViewerMode::Html,
        ]
        .into_iter()
        .find(|mode| mode.id() == wanted)
    }

    /// Клавиша Lister («Вид → 1…5») → режим; `None` — цифра не про режим.
    pub fn from_key(text: &str) -> Option<ViewerMode> {
        match text {
            "1" => Some(ViewerMode::Text),
            "2" => Some(ViewerMode::Binary),
            "3" => Some(ViewerMode::Hex),
            "4" => Some(ViewerMode::Image),
            "5" => Some(ViewerMode::Html),
            _ => None,
        }
    }
}

/// Строк дампа в файле `size` при ширине строки режима `mode`.
pub(super) fn dump_line_count(size: u64, mode: ViewerMode) -> usize {
    tn_core::preview::hex_line_count_with(size, dump_row_bytes(mode))
}

/// Ширина строки дампа: 16 байт у hex, 64 у «двоичного».
pub(super) fn dump_row_bytes(mode: ViewerMode) -> usize {
    if mode == ViewerMode::Binary {
        BINARY_ROW_BYTES
    } else {
        tn_core::preview::HEX_BYTES_PER_ROW
    }
}

/// Сколько байт в строке «двоичного» вида: строка вдвое шире hex-строки, зато без смещений и
/// шестнадцатеричных колонок — только печатные знаки на фиксированной длине.
pub const BINARY_ROW_BYTES: usize = 64;

/// Байты строки «двоичного» вида в показанный текст: печатные как есть, пробельные — пробелом,
/// прочие — точкой. Одна дверь для строки, экрана и выделения.
fn binary_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| {
            if (0x20..=0x7E).contains(byte) {
                char::from(*byte)
            } else if byte.is_ascii_whitespace() {
                ' '
            } else {
                '.'
            }
        })
        .collect()
}

/// Готовое содержимое файла для просмотра — то, что переживает закрытие окна.
/// Читает один раз `Shell::load_view_data`; повторный показ берёт копию отсюда, а не
/// перечитывает. Ключ — `PreviewKey` (путь, длина, время изменения), попадание
/// дополнительно сверяется с идентичностью элемента (`identity`), счётчики — в `state.preview`.
#[derive(Clone, Debug)]
pub(super) struct ViewerData {
    lines: Vec<String>,
    classes: Vec<tn_core::highlight::LineClass>,
    markup: Option<Vec<tn_core::markdown::MarkdownLine>>,
    bytes: u64,
    encoding: tn_fs::TextEncoding,
    line_ending: tn_fs::LineEnding,
    /// В файле и `CRLF`, и `LF` — окно говорит `CRLF+LF`, а не «CRLF» молча (`F4-17`).
    mixed: bool,
    truncated: bool,
    binary: bool,
    image: Option<tn_fs::ImageInfo>,
    stamp: Option<tn_fs::FileStamp>,
    /// Идентичность элемента при чтении: путь+размер+время может повторить
    /// подменённый целиком файл, а `FileId` — нет.
    identity: Option<tn_fs::ops::FileId>,
    has_ansi: bool,
    /// Вид, которым это прочитано: в кэш попадает только авто, поэтому у кэша всегда `Auto`.
    mode: ViewerMode,
    /// Заканчивался ли текст переводом строки: «Сохранить как…» и копия пишут файл как он был.
    trailing_newline: bool,
}

impl ViewerData {
    /// Просмотр из готовых данных: курсор, поиск и переключатели начинаются заново,
    /// содержимое — то, что было показано в прошлый раз.
    fn into_viewer(self, path: &Path) -> Viewer {
        // Двоичный файл читается окнами байтами: дескриптор — не содержимое,
        // поэтому он открывается заново на каждый показ, а в кэше его нет.
        let paged = match (&self.image, self.binary) {
            (None, true) => Some(tn_fs::PagedFile::new(
                path.to_path_buf(),
                self.bytes,
                tn_fs::TextEncoding::Utf8,
            )),
            _ => None,
        };
        // Статистика и оглавление считаются здесь, один раз на открытие: в кадре это был бы проход
        // по всему файлу на каждую отрисовку. У hex-дампа `lines` пустые (строки идут из
        // `PagedFile`), поэтому строки берутся из размера файла — иначе окно говорило «строк: 0»
        // при 125 строках дампа (находка D).
        let mut stats = tn_core::stats::TextStats::of(&self.lines);
        if self.binary && self.image.is_none() {
            stats.lines = dump_line_count(self.bytes, self.mode);
        }
        let headings: Vec<tn_core::markdown::Heading> = self
            .markup
            .as_deref()
            .map(tn_core::markdown::outline_from)
            .unwrap_or_default();
        let mut window = TextWindow::new(
            path.to_path_buf(),
            self.encoding,
            self.line_ending,
            self.truncated,
        );
        window.set_mixed(self.mixed);
        // Предел горизонтального сдвига — здесь, рядом со статистикой: это тот же
        // проход по строкам, а не новый на каждое нажатие `Alt+→`.
        let widest = self
            .lines
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        Viewer {
            window,
            lines: self.lines,
            classes: self.classes,
            markup: self.markup,
            fragment_line: 0,
            top_fragment: 0,
            markdown_layout: std::cell::RefCell::new(None),
            raw: false,
            bytes: self.bytes,
            binary: self.binary,
            image: self.image,
            paged,
            last_problem: None,
            stamp: self.stamp,
            mode: self.mode,
            trailing_newline: self.trailing_newline,
            external_change: false,
            // Цвета в файле есть — значит показываем цветами, пока человек не
            // тронул переключатель (`ansi_touched` сбрасывается вместе с окном).
            ansi: self.has_ansi,
            ansi_touched: false,
            has_ansi: self.has_ansi,
            widest,
            cursor: false,
            caret: (0, 0),
            anchor: None,
            pointer_origin: None,
            builtin: None,
            stats,
            headings,
        }
    }
}

impl Viewer {
    /// Пустой просмотрщик: переключатели выключены, файла нет. Нужен там, где содержимое приходит
    /// не с диска (справка `F1`): литерал `Viewer { … }` на двадцать полей разъезжался бы с полями.
    fn blank() -> Viewer {
        Viewer {
            window: TextWindow::new(
                PathBuf::new(),
                tn_fs::TextEncoding::Utf8,
                tn_fs::LineEnding::Lf,
                false,
            ),
            lines: Vec::new(),
            classes: Vec::new(),
            markup: None,
            fragment_line: 0,
            top_fragment: 0,
            markdown_layout: std::cell::RefCell::new(None),
            raw: false,
            bytes: 0,
            binary: false,
            image: None,
            paged: None,
            last_problem: None,
            stamp: None,
            mode: ViewerMode::Auto,
            trailing_newline: false,
            external_change: false,
            ansi: false,
            ansi_touched: false,
            has_ansi: false,
            widest: 0,
            cursor: false,
            caret: (0, 0),
            anchor: None,
            pointer_origin: None,
            builtin: None,
            stats: tn_core::stats::TextStats::default(),
            headings: Vec::new(),
        }
    }

    /// Метка файла на момент чтения: по ней `watch_text_now` решает, изменился ли файл.
    pub fn stamp(&self) -> Option<tn_fs::FileStamp> {
        self.stamp
    }

    /// Метка, которую человек принял кнопкой «Игнорировать».
    pub fn ignored_stamp(&self) -> Option<tn_fs::FileStamp> {
        self.window.ignored_stamp()
    }

    pub fn path(&self) -> &Path {
        self.window.path()
    }

    /// Справка вместо файла: `Markdown` или `Keys`. `None` — обычный файл.
    pub fn builtin(&self) -> Option<tn_core::help::Sheet> {
        self.builtin
    }

    /// Статистика документа: строки, слова, знаки.
    pub fn stats(&self) -> tn_core::stats::TextStats {
        self.stats
    }

    /// Подпись статистики: у усечённого файла сказано, что цифры — про начало.
    pub fn stats_label(&self) -> String {
        let label = self.stats.label();
        if self.window.truncated() {
            format!("{label} · показано начало")
        } else {
            label
        }
    }

    /// Оглавление: заголовки разметки по порядку строк файла.
    pub fn headings(&self) -> &[tn_core::markdown::Heading] {
        &self.headings
    }

    /// Что показать вместо пути: у справки пути нет, и врать пустой строкой
    /// нельзя — заголовок окна и `state.viewer.path` берут одно и то же.
    pub fn label(&self) -> String {
        match self.builtin {
            Some(sheet) => format!("справка: {}", sheet.title()),
            None => self.window.path().display().to_string(),
        }
    }

    pub fn line_count(&self) -> usize {
        // Картинка — не текст и не hex: её строки — карточка формата. Считать
        // ей hex-строки по размеру файла значило бы показывать «1 из 65» там,
        // где строк нет вовсе.
        if self.image.is_some() {
            return self.lines.len().max(1);
        }
        if self.binary {
            dump_line_count(self.bytes, self.mode)
        } else {
            self.lines.len()
        }
    }

    /// Вид показа: авто или выбранный из «Вида».
    pub fn mode(&self) -> ViewerMode {
        self.mode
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
        self.window.scroll()
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn binary(&self) -> bool {
        self.binary
    }

    pub fn truncated(&self) -> bool {
        self.window.truncated()
    }

    pub fn encoding(&self) -> tn_fs::TextEncoding {
        self.window.encoding()
    }

    pub fn line_ending(&self) -> tn_fs::LineEnding {
        self.window.line_ending()
    }

    /// Концы строк разные (`CRLF` и `LF` вперемешку).
    pub fn mixed(&self) -> bool {
        self.window.mixed()
    }

    /// Концы строк так, как их называет `state`: `mixed` или метка одного стиля.
    pub fn line_ending_id(&self) -> &'static str {
        self.window.line_ending_id()
    }

    /// Концы строк для заголовка: `CRLF+LF`, а не «CRLF» у смешанного файла.
    pub fn line_ending_label(&self) -> &'static str {
        self.window.line_ending_label()
    }

    /// Сколько строк в файле целиком: `None` — файл прочитан не весь (`F4-16`).
    pub fn lines_total(&self) -> Option<usize> {
        (!self.truncated()).then(|| self.line_count())
    }

    /// Сдвиг по горизонтали в знаках — окно срезает его с начала строки.
    pub fn hscroll(&self) -> usize {
        self.window.hscroll()
    }

    /// Общее окно просмотра — для дверей ширины и сдвига со стороны модели.
    pub(crate) fn text_window_mut(&mut self) -> &mut TextWindow {
        &mut self.window
    }

    // текстовый курсор и выделение

    /// Есть ли у этого показа текст, в котором можно поставить каретку.
    /// Картинка — не текст, каретки там нет. Markdown с включённой кареткой окно
    /// показывает строками модели (`rows` уже отдаёт текст без маркеров), hex и
    /// «двоичный» — строки дампа: выделять можно везде, где есть строки.
    pub fn can_have_cursor(&self) -> bool {
        self.image.is_none()
    }

    /// Показывать ли каретку (`F6`, как в Lister).
    pub fn cursor_on(&self) -> bool {
        self.cursor
    }

    /// Где стоит каретка, когда она включена; `None` — курсора в окне нет.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor.then_some(self.caret)
    }

    fn line_width(&self, row: usize) -> usize {
        self.shown_line(row)
            .map(|line| line.chars().count())
            .unwrap_or(0)
    }

    /// Текстовая строка в показанном виде: разметка Markdown рендерится в текст,
    /// иначе с неё снимается ANSI. Отдельной функцией над полями, а не методом:
    /// потоковый поиск слова зовёт её из замыкания, пока окно занято мутабельно.
    fn shown_text_line(
        lines: &[String],
        markup: Option<&[tn_core::markdown::MarkdownLine]>,
        raw: bool,
        row: usize,
    ) -> Option<String> {
        let line = lines.get(row)?;
        Some(match markup.filter(|_| !raw) {
            Some(markup) => markup
                .get(row)
                .map(tn_core::markdown::render)
                .map_or_else(String::new, |line| line.text),
            None => tn_core::highlight::strip_ansi(line),
        })
    }

    /// Строка в том виде, в каком она лежит в окне: текст, hex-дамп или строки
    /// по 64 знака. По ней считаются каретка, выделение и буфер — то же, что видно.
    fn shown_line(&self, row: usize) -> Option<String> {
        if self.binary {
            let shown = if self.mode == ViewerMode::Binary {
                self.binary_row(row)
            } else {
                self.hex_row(row)
            };
            return shown.map(|row| row.text);
        }
        Self::shown_text_line(&self.lines, self.markup.as_deref(), self.raw, row)
    }

    /// Строки для выделения: от `start` до `end` включительно, в координатах окна.
    fn shown_lines(&self, start: usize, end: usize) -> Option<Vec<String>> {
        if self.binary {
            return self.shown_dump_lines(start, end);
        }
        (start..=end).map(|row| self.shown_line(row)).collect()
    }

    /// Те же строки дампа, но диапазон читается блоками, а не открытием файла на строку:
    /// выделение и поиск слова ходят сюда по всему диапазону. Блок ограничен, чтобы
    /// `shown_lines(0, весь файл)` не держал файл в памяти целиком.
    fn shown_dump_lines(&self, start: usize, end: usize) -> Option<Vec<String>> {
        if start > end {
            return Some(Vec::new());
        }
        let paged = self.paged.as_ref()?;
        let width = dump_row_bytes(self.mode);
        const BLOCK_ROWS: usize = 256;
        let mut lines = Vec::with_capacity(end - start + 1);
        let mut row = start;
        while row <= end {
            let block_end = (row + BLOCK_ROWS - 1).min(end);
            let offset = (row as u64) * width as u64;
            let bytes = paged
                .read_bytes(offset, (block_end - row + 1) * width)
                .ok()?;
            for block_row in row..=block_end {
                let rel = (block_row - row) * width;
                if rel >= bytes.len() {
                    return None;
                }
                let chunk = &bytes[rel..(rel + width).min(bytes.len())];
                let text = if self.mode == ViewerMode::Binary {
                    binary_text(chunk)
                } else {
                    let row_offset = (block_row as u64) * width as u64;
                    tn_core::preview::HexRow::from_chunk(row_offset, chunk).label()
                };
                lines.push(text);
            }
            row = block_end + 1;
        }
        Some(lines)
    }

    /// Включить/выключить каретку. Выключение снимает и выделение: без курсора
    /// непонятно, от чего оно тянется.
    pub fn toggle_cursor(&mut self) -> bool {
        if !self.can_have_cursor() {
            return false;
        }
        self.cursor = !self.cursor;
        if self.cursor {
            // Каретка появляется в видном месте: верх окна, а не начало файла,
            // если человек уже пролистал.
            let row = self
                .window
                .scroll()
                .min(self.line_count().saturating_sub(1));
            self.caret = (row, self.caret.1.min(self.line_width(row)));
        } else {
            self.anchor = None;
        }
        true
    }

    /// Упорядоченное выделение для `state` и футера. `None` — не выделено ничего.
    pub fn selection(&self) -> Option<tn_core::textwin::TextSelection> {
        let text = self.selected_text()?;
        tn_core::textwin::TextSelection::new(self.anchor?, self.caret, &text)
    }

    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    /// Выделенный текст как он ляжет в буфер; `None` — выделения нет.
    pub fn selected_text(&self) -> Option<String> {
        let anchor = self.anchor?;
        if anchor == self.caret {
            return None;
        }
        let start = anchor.min(self.caret);
        let end = anchor.max(self.caret);
        let lines = self.shown_lines(start.0, end.0)?;
        // Строки собраны с `start.0`, поэтому в локальных координатах это с нуля.
        let local_start = (0, start.1);
        let local_end = (end.0 - start.0, end.1);
        tn_core::textwin::selected_text(&lines, local_start, local_end)
    }

    /// Снять выделение, оставив каретку на месте. `false` — снимать было нечего.
    pub fn clear_selection(&mut self) -> bool {
        if self.anchor.is_none() {
            return false;
        }
        self.anchor = None;
        self.refresh_word_matches();
        true
    }

    /// Слово под выделением: только если выделено ровно слово.
    pub fn selected_word(&self) -> Option<&str> {
        self.window.selected_word()
    }

    /// Вхождения этого слова в показанном тексте — `(строка, колонка)` с нуля.
    pub fn word_matches(&self) -> &[(usize, usize)] {
        self.window.word_matches()
    }

    /// Подпись счётчика для футера: `слово foo: 3`. `None` — слово не выделено.
    pub fn word_label(&self) -> Option<String> {
        let word = self.window.word.as_deref()?;
        Some(tn_core::textwin::word_label(
            word,
            self.window.word_matches.len(),
        ))
    }

    /// Строки (с нуля) для рисок на треке полосы: совпадения поиска, без повторов.
    pub fn track_lines(&self) -> Vec<usize> {
        tn_core::textwin::track_lines(&self.window.matches)
    }

    /// Пересчитать слово и его вхождения. Дорого только при смене слова: протяжка внутри
    /// одного слова файл не перечитывает.
    pub fn refresh_word_matches(&mut self) {
        let word = self
            .selected_text()
            .as_deref()
            .and_then(tn_core::textwin::selected_word)
            .map(str::to_string);
        if word.as_deref() == self.window.selected_word() {
            return;
        }
        if self.binary {
            // Дамп и так читается блоками по диапазону; вхождения по нему прежним путём.
            let last = self.line_count().saturating_sub(1);
            let lines = self.shown_lines(0, last).unwrap_or_default();
            self.window.refresh_word(word, &lines);
        } else {
            // Текстовый режим: строки рендерятся по одной прямо в поиск слова.
            // Замыкание берёт поля по отдельности: `self.shown_line` занял бы
            // всё окно целиком и не дал бы мутабельного займа на `refresh`.
            let count = self.line_count();
            self.window.refresh_word_iter(
                word,
                (0..count).map(|row| {
                    Self::shown_text_line(&self.lines, self.markup.as_deref(), self.raw, row)
                        .unwrap_or_default()
                }),
            );
        }
    }

    /// Нажатие в тексте начинает протяжку: с этого места автопрокрутка за краем законна.
    pub fn begin_drag(&mut self) {
        self.window.begin_drag();
    }

    /// Кнопка отпущена — протяжка кончилась. `true` — она была.
    pub fn end_drag(&mut self) -> bool {
        self.window.end_drag()
    }
    pub fn dragging(&self) -> bool {
        self.window.is_dragging()
    }

    /// Протяжка ушла за верхний (`direction < 0`) или нижний край: окно едет на строку,
    /// А каретка дотягивает выделение до первой/последней видимой строки.
    /// `false` — тянуть нечего: окно уже у края, каретки нет или это не протяжка.
    pub fn pointer_drag_overflow(
        &mut self,
        direction: isize,
        visible: usize,
        granularity: tn_core::edit::Granularity,
    ) -> bool {
        if !self.window.dragging || !self.cursor || !self.can_have_cursor() {
            return false;
        }
        let visible = visible.max(1);
        let last = self.line_count().saturating_sub(1);
        let old = self.window.scroll();
        let next = tn_core::textwin::clamp_scroll(old, direction.signum(), last);
        if next == old {
            return false;
        }
        self.window.set_scroll(next);
        // Крайняя видимая строка: вверх — верх окна, вниз — последняя видимая (и не дальше файла).
        let row = if direction < 0 {
            next
        } else {
            (next + visible - 1).min(last)
        };
        let col = self.caret.1.min(self.line_width(row));
        self.pointer_drag(row, col, granularity);
        true
    }

    /// `Ctrl+A`: каретка в конце текста, якорь в начале. Пустой файл — выделения нет.
    pub fn select_all(&mut self) -> bool {
        let count = self.line_count();
        if !self.can_have_cursor() || count == 0 {
            return false;
        }
        self.cursor = true;
        self.anchor = Some((0, 0));
        let last = count - 1;
        self.caret = (last, self.line_width(last));
        self.caret != (0, 0)
    }

    /// Клик мышью в тексте просмотра: каретка включается сама (иначе выделение нечем снять),
    /// `1` клик — точка под курсором, `2` — слово, `3` — логическая строка целиком.
    /// Строки и колонки — те же, что видит окно: `shown_line` с уже скрытыми маркерами.
    pub fn pointer_down(
        &mut self,
        row: usize,
        col: usize,
        granularity: tn_core::edit::Granularity,
    ) -> bool {
        // Нажатие — начало протяжки: автопрокрутка за краем опирается на это.
        self.window.dragging = true;
        if !self.can_have_cursor() {
            return false;
        }
        let last = self.line_count().saturating_sub(1);
        let row = row.min(last);
        let col = col.min(self.line_width(row));
        self.cursor = true;
        match granularity {
            tn_core::edit::Granularity::Char => {
                self.anchor = Some((row, col));
                self.caret = (row, col);
            }
            tn_core::edit::Granularity::Word => {
                let line = self.shown_line(row).unwrap_or_default();
                let (start, end) = tn_core::edit::word_bounds(&line, col);
                self.anchor = Some((row, start));
                self.caret = (row, end);
            }
            tn_core::edit::Granularity::Line => {
                self.anchor = Some((row, 0));
                self.caret = if row + 1 < self.line_count() {
                    (row + 1, 0)
                } else {
                    (row, self.line_width(row))
                };
            }
        }
        self.pointer_origin = Some((self.anchor.unwrap_or(self.caret), self.caret));
        self.refresh_word_matches();
        self.has_selection()
    }

    /// Протяжка мышью: тот же разряд, что у нажатия — по знакам, словам или строкам.
    /// Каретка идёт за курсором, якорь остаётся на месте нажатия.
    pub fn pointer_drag(
        &mut self,
        row: usize,
        col: usize,
        granularity: tn_core::edit::Granularity,
    ) {
        if !self.cursor || !self.can_have_cursor() {
            return;
        }
        let last = self.line_count().saturating_sub(1);
        let row = row.min(last);
        let col = col.min(self.line_width(row));
        match granularity {
            tn_core::edit::Granularity::Char => self.caret = (row, col),
            tn_core::edit::Granularity::Word => {
                let line = self.shown_line(row).unwrap_or_default();
                let (start, end) = tn_core::edit::word_bounds(&line, col);
                let (origin_start, origin_end) = self
                    .pointer_origin
                    .unwrap_or((self.anchor.unwrap_or(self.caret), self.caret));
                if (row, start) < origin_start {
                    // При движении назад правую границу исходного слова включаем в выделение.
                    self.anchor = Some(origin_end);
                    self.caret = (row, start);
                } else {
                    self.anchor = Some(origin_start);
                    self.caret = (row, end);
                }
            }
            tn_core::edit::Granularity::Line => {
                let (origin_start, origin_end) = self
                    .pointer_origin
                    .unwrap_or((self.anchor.unwrap_or(self.caret), self.caret));
                let target_start = (row, 0);
                let target_end = if row + 1 < self.line_count() {
                    (row + 1, 0)
                } else {
                    (row, self.line_width(row))
                };
                if target_start < origin_start {
                    // Конец выделенной строки — начало следующей строки (или EOF).
                    self.anchor = Some(origin_end);
                    self.caret = target_start;
                } else {
                    self.anchor = Some(origin_start);
                    self.caret = target_end;
                }
            }
        }
        self.refresh_word_matches();
    }

    /// Движение каретки: `up`/`down`/`left`/`right`/`home`/`end`/`pageup`/`pagedown`.
    /// `false` — клавиша не про каретку (её обработает окно дальше).
    fn move_caret(&mut self, key: &str, page: usize) -> bool {
        if !self.cursor {
            return false;
        }
        let last = self.line_count().saturating_sub(1);
        let (row, col) = self.caret;
        let next = match key {
            "up" => (
                row.saturating_sub(1),
                col.min(self.line_width(row.saturating_sub(1))),
            ),
            "down" => {
                let down = (row + 1).min(last);
                (down, col.min(self.line_width(down)))
            }
            "left" => {
                if col > 0 {
                    (row, col - 1)
                } else if row > 0 {
                    (row - 1, self.line_width(row - 1))
                } else {
                    (row, col)
                }
            }
            "right" => {
                if col < self.line_width(row) {
                    (row, col + 1)
                } else if row < last {
                    (row + 1, 0)
                } else {
                    (row, col)
                }
            }
            "home" => (row, 0),
            "end" => (row, self.line_width(row)),
            "pageup" => {
                let up = row.saturating_sub(page.max(1));
                (up, col.min(self.line_width(up)))
            }
            "pagedown" => {
                let down = (row + page.max(1)).min(last);
                (down, col.min(self.line_width(down)))
            }
            _ => return false,
        };
        self.caret = next;
        true
    }

    /// `Shift` ставит якорь при первом движении; повторное движение его не сдвигает.
    fn start_selection(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some(self.caret);
        }
    }

    /// Окно едет за кареткой, а не наоборот: та же арифметика, что у правки.
    fn follow_cursor(&mut self, visible: usize) {
        self.window
            .scroll_to_cursor(self.caret.0, visible, self.line_count().max(1));
    }

    /// Сколько знаков в самой длинной строке: дальше сдвигать нечего. Значение
    /// посчитано при открытии (`widest`): файл на 10 000 строк больше не
    /// перебирается на каждое `Alt+←`/`Alt+→`.
    fn widest_line(&self) -> usize {
        self.widest
    }

    /// `Alt+←`/`Alt+→`: сдвинуть окно по горизонтали. Возвращает `false`,
    /// когда сдвигать некуда — тогда это честный отказ, а не тишина.
    fn shift_horizontal(&mut self, delta: isize) -> bool {
        let limit = self.widest_line();
        self.window.shift_horizontal(delta, limit)
    }

    pub fn query(&self) -> &str {
        self.window.query()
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

    /// Текст файла как он читается: строки через перевод строки и перевод строки в конце, если он был
    /// (строки в `lines` его не хранят). То, что уходит в буфер и в «Сохранить как…».
    pub fn plain_text(&self) -> String {
        let mut text = self.raw_text();
        if self.trailing_newline && !text.is_empty() {
            text.push('\n');
        }
        text
    }

    fn toggle_raw(&mut self) -> bool {
        if self.markup.is_none() {
            return false;
        }
        self.raw = !self.raw;
        self.top_fragment = 0;
        true
    }

    fn set_raw(&mut self, raw: bool) -> bool {
        if self.markup.is_none() {
            return false;
        }
        self.raw = raw;
        self.top_fragment = 0;
        true
    }

    /// Сколько совпадений нашлось и какое из них текущее (с единицы).
    pub fn matches(&self) -> usize {
        self.window.matches_count()
    }
    pub fn current_match(&self) -> Option<usize> {
        self.window.current_match()
    }

    /// Номер текущей найденной строки с единицы.
    pub fn hit(&self) -> Option<usize> {
        self.window.hit()
    }

    /// Строка (с единицы), на которой остановился `F8`. `None` — ещё не искали или файл перечитан.
    /// Нужна, чтобы «где я» было видно снаружи, а не только по прокрутке.
    pub fn problem_line(&self) -> Option<usize> {
        self.last_problem.map(|line| line + 1)
    }

    /// Строка и колонка текущего совпадения с нуля.
    pub fn hit_position(&self) -> Option<(usize, usize)> {
        self.window
            .current
            .and_then(|index| self.window.matches.get(index).copied())
    }

    /// Cache visual row boundaries separately from source-line positions.
    /// Search, outline and displayed source line numbers continue to use source rows.
    fn ensure_markdown_layout(&self, wrap: bool, cols: usize) {
        let cols = cols.max(1);
        let cache = self.markdown_layout.borrow();
        if cache
            .as_ref()
            .is_some_and(|layout| layout.cols == cols && layout.wrap == wrap)
        {
            return;
        }
        drop(cache);
        let Some(markup) = self.markup.as_ref() else {
            return;
        };
        let mut starts = Vec::with_capacity(markup.len() + 1);
        starts.push(0usize);
        for line in markup {
            let height = match &line.kind {
                tn_core::markdown::MarkdownKind::TableRow {
                    cells,
                    widths,
                    header,
                } => tn_core::markdown::render_table_row_fit(cells, widths, *header, cols).len(),
                tn_core::markdown::MarkdownKind::TableRule { .. } => 1,
                _ if wrap => tn_core::markdown::render(line)
                    .text
                    .chars()
                    .count()
                    .div_ceil(cols)
                    .max(1),
                _ => 1,
            };
            starts.push(
                starts
                    .last()
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(height.max(1)),
            );
        }
        *self.markdown_layout.borrow_mut() = Some(MarkdownLayout { cols, wrap, starts });
    }

    fn markdown_top_fragment(&self, line: usize) -> usize {
        if self.fragment_line == line {
            self.top_fragment
        } else {
            0
        }
    }

    fn visual_metrics(&self, wrap: bool, cols: usize) -> (usize, usize) {
        if self.raw || self.markup.is_none() {
            return (self.line_count(), self.window.scroll());
        }
        self.ensure_markdown_layout(wrap, cols);
        let cache = self.markdown_layout.borrow();
        let Some(layout) = cache.as_ref() else {
            return (self.line_count(), self.window.scroll());
        };
        let total = layout.starts.last().copied().unwrap_or(0);
        let line = self
            .window
            .scroll()
            .min(layout.starts.len().saturating_sub(2));
        let start = layout.starts.get(line).copied().unwrap_or(0);
        let height = layout
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or(start + 1)
            .saturating_sub(start);
        let fragment = self
            .markdown_top_fragment(line)
            .min(height.saturating_sub(1));
        (total, start.saturating_add(fragment))
    }

    fn set_visual_top(&mut self, visual: usize, visible: usize, wrap: bool, cols: usize) {
        self.ensure_markdown_layout(wrap, cols);
        let cache = self.markdown_layout.borrow();
        let Some(layout) = cache.as_ref() else {
            return;
        };
        let total = layout.starts.last().copied().unwrap_or(0);
        if total == 0 {
            return;
        }
        let visual = visual.min(total.saturating_sub(visible.max(1)));
        let line = layout
            .starts
            .partition_point(|start| *start <= visual)
            .saturating_sub(1)
            .min(layout.starts.len().saturating_sub(2));
        let fragment = visual - layout.starts[line];
        drop(cache);
        self.window.set_scroll(line);
        self.fragment_line = line;
        self.top_fragment = fragment;
    }

    /// Видимые строки — **как их видно**: при переносе логическая строка ломается по
    /// `cols`, при выключенном переносе сдвиг срезает её начало. Окно и протокол берут одно и то же
    /// отсюда, поэтому «в окне одно, в `view` другое» невозможно по построению.
    pub fn rows(&self, visible: usize, wrap: bool, cols: usize) -> Vec<ViewerRow> {
        let visible = visible.max(1);
        if self.image.is_some() {
            // Карточка: формат, размеры, размер файла и честная строка о том,
            // что содержимое показывается картинкой, а не дампом.
            let end = (self.window.scroll() + visible).min(self.lines.len());
            return (self.window.scroll()..end)
                .map(|index| ViewerRow {
                    number: String::new(),
                    text: self.lines[index].clone(),
                    class: tn_core::highlight::LineClass::Plain,
                    runs: Vec::new(),
                })
                .collect();
        }
        if self.binary {
            return if self.mode == ViewerMode::Binary {
                self.binary_rows(visible)
            } else {
                self.hex_rows(visible)
            };
        }
        if self.lines.is_empty() {
            return vec![ViewerRow {
                number: String::new(),
                text: "файл пуст".to_string(),
                class: tn_core::highlight::LineClass::Plain,
                runs: Vec::new(),
            }];
        }
        let top_line = self.window.scroll();
        let top_fragment = if self.markup.is_some() && !self.raw {
            self.ensure_markdown_layout(wrap, cols);
            let cache = self.markdown_layout.borrow();
            let height = cache
                .as_ref()
                .and_then(|layout| {
                    Some(
                        layout
                            .starts
                            .get(top_line + 1)?
                            .saturating_sub(*layout.starts.get(top_line)?),
                    )
                })
                .unwrap_or(1);
            self.markdown_top_fragment(top_line)
                .min(height.saturating_sub(1))
        } else {
            0
        };
        let end = (top_line + visible.min(self.lines.len())).min(self.lines.len());
        let mut rows: Vec<ViewerRow> = (self.window.scroll()..end)
            .map(|index| {
                let class = self.classes.get(index).copied().unwrap_or_default();
                // Таблица перерисовывается под ширину окна целиком (`cols` известно
                // и без переноса): колонки ужимаются под бюджет, текст ячеек
                // переносится внутри своих колонок. Резать готовую строку поперёк
                // (`fold`) или листать её горизонтальным сдвигом — значит показать
                // таблицу битой: правый край уезжает за окно, колонки «пляшут».
                // Проверка — до обычного рендера: табличную строку обычный путь
                // всё равно выбросил бы, целиком заменив её fitted-вариантом.
                if let Some(markup) = self.markup.as_ref().filter(|_| !self.raw)
                    && let Some(line) = markup.get(index)
                {
                    let fitted: Option<Vec<tn_core::markdown::RenderedLine>> = match &line.kind {
                        tn_core::markdown::MarkdownKind::TableRow {
                            cells,
                            widths,
                            header,
                        } => Some(tn_core::markdown::render_table_row_fit(
                            cells, widths, *header, cols,
                        )),
                        tn_core::markdown::MarkdownKind::TableRule { widths } => {
                            Some(vec![tn_core::markdown::render_table_rule_fit(widths, cols)])
                        }
                        _ => None,
                    };
                    if let Some(fitted) = fitted {
                        return fitted
                            .into_iter()
                            .enumerate()
                            .map(|(part_index, rendered)| ViewerRow {
                                number: if part_index == 0 {
                                    format!("{:>6}", index + 1)
                                } else {
                                    String::new()
                                },
                                text: rendered.text,
                                class,
                                runs: rendered.runs,
                            })
                            .collect();
                    }
                }
                // `.md` показывается разметкой: маркеры скрыты, куски (жирный, курсив, код, ссылка)
                // раскладывает окно. Исходник остаётся в `lines` — по нему идут поиск и номера строк, а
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
                // Один источник строк для окна и протокола: перенос ломает строку по
                // ширине окна, сдвиг срезает начало. Номер строки — только у первого куска:
                // продолжение принадлежит той же строке файла.
                if wrap {
                    let mut folded = tn_core::textwin::fold_limited(
                        &text,
                        cols,
                        visible.saturating_add(top_fragment),
                    );
                    let mut parts = Vec::with_capacity(folded.len());
                    // `fold` режет строку подряд кусками по `cols` знаков, поэтому диапазон
                    // каждой части известен: куски разметки нарезаются по тем же границам и
                    // доезжают до своей части. Раньше здесь стояло `runs: Vec::new()` — и в
                    // режиме переноса разметка ехала в окно голым текстом, таблицы в том числе.
                    let mut start = 0usize;
                    for (part_index, part) in folded.drain(..).enumerate() {
                        let end = start + part.chars().count();
                        parts.push(ViewerRow {
                            number: if part_index == 0 {
                                format!("{:>6}", index + 1)
                            } else {
                                String::new()
                            },
                            runs: slice_runs(&runs, start, end),
                            text: part,
                            class,
                        });
                        start = end;
                    }
                    parts
                } else {
                    vec![ViewerRow {
                        number: format!("{:>6}", index + 1),
                        text: tn_core::textwin::shift(&text, self.window.hscroll()),
                        class,
                        runs,
                    }]
                }
            })
            .flatten()
            .skip(top_fragment)
            .take(visible)
            .collect();
        if top_fragment > 0
            && let Some(first) = rows.first_mut()
        {
            first.number = format!("{:>6}", top_line + 1);
        }
        // Пояснение о неполном файле — только если в окне есть свободная строка:
        // иначе строк стало бы `visible + 1`, и окно считало бы высоту неверно.
        if self.window.truncated() && end == self.lines.len() && rows.len() < visible {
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

    /// Одна строка «двоичного» вида: 64 печатных знака (`.` на месте непечатаемых).
    fn binary_row(&self, index: usize) -> Option<ViewerRow> {
        let offset = (index as u64) * BINARY_ROW_BYTES as u64;
        let paged = self.paged.as_ref()?;
        let bytes = paged
            .read_bytes(offset, BINARY_ROW_BYTES)
            .ok()
            .filter(|bytes| !bytes.is_empty())?;
        Some(ViewerRow {
            number: String::new(),
            text: binary_text(&bytes),
            class: tn_core::highlight::LineClass::Plain,
            runs: Vec::new(),
        })
    }

    /// Одна строка hex-дампа: смещение, байты и ASCII.
    fn hex_row(&self, index: usize) -> Option<ViewerRow> {
        let width = tn_core::preview::HEX_BYTES_PER_ROW;
        let offset = (index as u64) * width as u64;
        let paged = self.paged.as_ref()?;
        let bytes = paged.read_bytes(offset, width).ok()?;
        if bytes.is_empty() {
            return None;
        }
        let row = tn_core::preview::HexRow::from_chunk(offset, &bytes);
        Some(ViewerRow {
            number: String::new(),
            text: row.label(),
            class: tn_core::highlight::LineClass::Plain,
            runs: Vec::new(),
        })
    }

    /// «Двоичный (фиксированная длина строки)»: те же окна байт, что у hex, но строка — 64
    /// печатных знака (`.` на месте непечатаемых), без смещений и колонок.
    fn binary_rows(&self, visible: usize) -> Vec<ViewerRow> {
        // Видимый экран читается одним диапазоном: построчное чтение открывало
        // файл заново на каждую строку кадра.
        let Some(paged) = self.paged.as_ref() else {
            return Vec::new();
        };
        let offset = (self.window.scroll() as u64) * BINARY_ROW_BYTES as u64;
        // Ошибка чтения (файл изменился или исчез после открытия) — видимая
        // строка, а не пустой список: пустота неотличима от конца файла.
        let bytes = match paged.read_bytes(offset, visible * BINARY_ROW_BYTES) {
            Ok(bytes) => bytes,
            Err(error) => {
                return vec![ViewerRow {
                    number: String::new(),
                    text: format!("ошибка чтения: {error}"),
                    class: tn_core::highlight::LineClass::Plain,
                    runs: Vec::new(),
                }];
            }
        };
        bytes
            .chunks(BINARY_ROW_BYTES)
            .map(|chunk| ViewerRow {
                number: String::new(),
                text: binary_text(chunk),
                class: tn_core::highlight::LineClass::Plain,
                runs: Vec::new(),
            })
            .collect()
    }

    fn hex_rows(&self, visible: usize) -> Vec<ViewerRow> {
        // Видимый экран читается одним диапазоном: построчное чтение открывало
        // файл заново на каждую строку кадра.
        let Some(paged) = self.paged.as_ref() else {
            return Vec::new();
        };
        let width = tn_core::preview::HEX_BYTES_PER_ROW;
        let offset = (self.window.scroll() as u64) * width as u64;
        let bytes = match paged.read_bytes(offset, visible * width) {
            Ok(bytes) => bytes,
            Err(error) => {
                return vec![ViewerRow {
                    number: String::new(),
                    text: format!("ошибка чтения: {error}"),
                    class: tn_core::highlight::LineClass::Plain,
                    runs: Vec::new(),
                }];
            }
        };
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
        let count = self.line_count();
        self.window.scroll_by(delta, visible, count);
    }

    fn scroll_to(&mut self, line: usize, visible: usize) {
        // Найденная строка встаёт в середину окна: сверху и снизу остаётся
        // контекст, как в первой версии.
        self.top_fragment = 0;
        if self.markup.is_some() && !self.raw {
            let position = {
                let cache = self.markdown_layout.borrow();
                cache.as_ref().and_then(|layout| {
                    layout
                        .starts
                        .get(line.saturating_sub(1))
                        .copied()
                        .map(|target| (target, layout.wrap, layout.cols))
                })
            };
            if let Some((target, wrap, cols)) = position {
                self.set_visual_top(target.saturating_sub(visible / 2), visible, wrap, cols);
                return;
            }
        }
        let count = self.line_count();
        self.window.scroll_to(line, visible, count);
    }

    /// По чему ищет окно: `"shown"` — по тому, что видно (разметка скрывает маркеры),
    /// `"source"` — по исходнику (режим «Исходник», файл без разметки, hex/двоичный).
    /// Одно слово в `state.viewer.search_in`: агент должен видеть, что искали не по тому,
    /// что человек читает глазами.
    pub fn search_in(&self) -> &'static str {
        if self.markup.as_ref().filter(|_| !self.raw).is_some() {
            "shown"
        } else {
            "source"
        }
    }

    /// Снять запрос и старые подсветки, когда строка поиска очищена или открыта заново.
    pub fn clear_search(&mut self) {
        self.window.clear_search();
    }

    /// Ищет все совпадения и встаёт на первое. `None` — не нашлось.
    ///
    /// Ищем по **показанному** тексту: в разметке `##` и `**` на экране не видны, и находить их
    /// значило водить человека по строкам, которых он не видит (`F3-23`). Номера строк при этом
    /// остаются номерами исходника — строка разметки рендерится в одну строку окна.
    fn search(&mut self, query: &str) -> Option<usize> {
        self.window.set_query(query);
        // Показанный текст рендерится по строке прямо в поиск: весь документ
        // вторым списком в память не собирается.
        let found = if self.search_in() == "shown" {
            tn_core::textwin::match_positions_iter(
                (0..self.lines.len()).map(|row| self.shown_line(row).unwrap_or_default()),
                query,
            )
        } else {
            tn_core::textwin::match_positions(&self.lines, query)
        };
        self.window.store_matches(found)
    }

    /// Следующее/предыдущее совпадение — `n`/`N` в просмотре. Шаг идёт по списку
    /// вхождений (`textwin::step_index`), окно центрируется на строке вхождения.
    fn step_match(&mut self, delta: isize, visible: usize) -> Option<usize> {
        let index = self.window.step_index_in(delta)?;
        let line = self.window.match_at(index)?.0 + 1;
        self.scroll_to(line, visible);
        Some(line)
    }

    /// Следующая строка с ошибкой или предупреждением — `F8` в просмотре, назад — `Shift+F8`.
    ///
    /// Отсчёт: первый `F8` берёт верхнюю **видимую** строку включительно, повторный — строку за
    /// найденной, `Shift+F8` — перед ней. Раньше старт был `scroll + delta`, то есть со следующей
    /// строки окна: ошибка в первой видимой строке не находилась вовсе (`F3-22`).
    fn step_problem(&mut self, delta: isize, visible: usize) -> Option<usize> {
        let last = self.classes.len().checked_sub(1)? as isize;
        let start = match self.last_problem {
            Some(found) => found as isize + delta,
            // Назад без якоря — с нижней видимой строки, иначе ошибка внутри окна не нашлась бы.
            None if delta < 0 => (self.window.scroll() as isize + visible as isize - 1).min(last),
            None => (self.window.scroll() as isize).min(last),
        };
        let mut index = start;
        while (0..=last).contains(&index) {
            if let tn_core::highlight::LineClass::Log(level) = self.classes[index as usize] {
                if level.is_problem() {
                    self.last_problem = Some(index as usize);
                    let line = index as usize + 1;
                    self.scroll_to(line, visible);
                    return Some(line);
                }
            }
            index += delta;
        }
        None
    }
}

impl Shell {
    /// Сосед по каталогу: `+1` — следующий файл, `-1` — предыдущий. Листаются только файлы:
    /// каталог в просмотр не открывается, и «следующий» не должен упираться в папку. Предел —
    /// не ошибка окна, а честный ответ: дальше файлов нет.
    pub fn viewer_step_file(&mut self, delta: isize) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        // У справки нет ни каталога, ни соседей: честный отказ, а не «файл,
        // которого нет» в заголовке.
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        let current = viewer.path().to_path_buf();
        let side = self.active;
        let files: Vec<std::path::PathBuf> = self
            .pane(side)
            .rows()
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        // Просмотр мог быть открыт не из панели (`viewer open <путь>`): тогда
        // соседей у него нет, и это видно по ответу, а не по молчанию.
        let Some(index) = files.iter().position(|path| path == &current) else {
            return Outcome::Error("viewer-not-in-pane".to_string());
        };
        let next = index as isize + delta;
        if next < 0 || next as usize >= files.len() {
            return Outcome::Error(
                if delta > 0 {
                    "no-next-file"
                } else {
                    "no-previous-file"
                }
                .to_string(),
            );
        }
        let path = files[next as usize].clone();
        self.open_view_path(&path)
    }

    /// `Ctrl+Home`/`Ctrl+End` в просмотре: в начало или в конец файла.
    pub fn viewer_to_edge(&mut self, end: bool) -> Outcome {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let visible = self.text_rows_count(kind);
        let cols = self.text_cols_count(kind);
        let wrap = self.text_wrap;
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.markup.is_some() && !viewer.raw {
            viewer.set_visual_top(if end { usize::MAX } else { 0 }, visible, wrap, cols);
        } else {
            let line = if end { viewer.line_count() } else { 1 };
            viewer.scroll_to(line, visible);
        }
        Outcome::Done
    }

    /// Оглавление открытого окна: заголовки разметки по порядку строк.
    pub fn viewer_outline(&self) -> Vec<tn_core::markdown::Heading> {
        self.viewer
            .as_ref()
            .map(|viewer| viewer.headings().to_vec())
            .unwrap_or_default()
    }

    /// Оглавление списком — для двери `view outline` и для агента. Номера — по порядку
    /// заголовков, а не по строкам: строку человек видит в окне, а `Ctrl+G` принимает и её.
    pub fn viewer_outline_text(&self) -> String {
        let headings = self.viewer_outline();
        if headings.is_empty() {
            return "none\n".to_string();
        }
        let mut out = String::new();
        for (index, heading) in headings.iter().enumerate() {
            let indent = "  ".repeat(heading.level.saturating_sub(1) as usize);
            out.push_str(&format!("{}. {indent}{}\n", index + 1, heading.label()));
        }
        out
    }

    /// `Ctrl+J` в просмотре: оглавление списком — как `Ctrl+G`, только по
    /// заголовкам. Нечего показать — честный отказ, а не пустое окно.
    pub fn open_outline(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.headings().is_empty() {
            return Outcome::Error("no-headings".to_string());
        }
        let headings = viewer.headings().to_vec();
        let _ = self.dialog_open(tn_core::dialog::Dialog::goto_heading(&headings));
        Outcome::Done
    }

    /// `Enter` в оглавлении: к заголовку по номеру в списке (с нуля).
    pub fn viewer_goto_heading_index(&mut self, index: usize) -> Outcome {
        let Some(heading) = self.viewer_outline().get(index).cloned() else {
            return Outcome::Error(format!("heading-out-of-range: {index}"));
        };
        self.viewer_goto_line(heading.line)
    }

    /// Дверь `view heading <номер|часть названия>`: прыжок мимо диалога. Номер — с единицы, как
    /// в `view outline`; текст ищется без учёта регистра по первым подходящим заголовкам.
    pub fn viewer_goto_heading(&mut self, input: &str) -> Outcome {
        let text = input.trim();
        if text.is_empty() {
            return Outcome::Error("bad-heading: empty".to_string());
        }
        let headings = self.viewer_outline();
        if headings.is_empty() {
            return Outcome::Error("no-headings".to_string());
        }
        if let Ok(number) = text.parse::<usize>() {
            if number == 0 || number > headings.len() {
                return Outcome::Error(format!(
                    "heading-out-of-range: {number} (1..={})",
                    headings.len()
                ));
            }
            return self.viewer_goto_heading_index(number - 1);
        }
        let needle = text.to_lowercase();
        match headings
            .iter()
            .position(|heading| heading.text.to_lowercase().contains(&needle))
        {
            Some(index) => self.viewer_goto_heading_index(index),
            None => Outcome::Error(format!("heading-not-found: {text}")),
        }
    }

    /// Статистика открытого документа: строки, слова, знаки.
    pub fn viewer_stats(&self) -> Option<tn_core::stats::TextStats> {
        self.viewer.as_ref().map(Viewer::stats)
    }

    /// Статистика текстом — для двери `view stats`.
    pub fn viewer_stats_text(&self) -> String {
        match self.viewer.as_ref() {
            Some(viewer) => viewer.stats_label(),
            None => "none".to_string(),
        }
    }

    /// Открыть справку в окне просмотра (`F1`, меню «Справка»).
    /// Справка — такой же `Viewer`, только строки собраны в памяти: поиск, переход к строке,
    /// оглавление и прокрутка работают как в файле, а `✗` — тот же знак, что в меню. Что было в
    /// окне до неё, помнится на один шаг (`help_back`): `Esc` возвращает файл.
    pub fn open_sheet(&mut self, sheet: tn_core::help::Sheet) -> Outcome {
        let lines: Vec<String> = match sheet {
            tn_core::help::Sheet::Markdown => tn_core::help::markdown_sheet(),
            tn_core::help::Sheet::Keys => self.keys_sheet(),
        };
        let markup = tn_core::markdown::parse(&lines);
        let classes = markup
            .iter()
            .map(|line| tn_core::markdown::line_class(&line.kind))
            .collect();
        let headings = tn_core::markdown::outline_from(&markup);
        let stats = tn_core::stats::TextStats::of(&lines);
        let bytes = lines.iter().map(|line| line.len() as u64 + 1).sum();
        // Справка поверх справки не копит стек: `Esc` ведёт туда, откуда пришли.
        if !self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.builtin().is_some())
        {
            self.help_back = self.viewer.take().map(Box::new);
        }
        // Справка — тот же `Viewer`, только без файла: общий конструктор
        // (`Viewer::blank`) держит умолчания в одном месте, чтобы новое поле не
        // пришлось прописывать в двух литералах.
        let widest = lines
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        self.viewer = Some(Viewer {
            lines,
            classes,
            markup: Some(markup),
            bytes,
            builtin: Some(sheet),
            stats,
            headings,
            widest,
            ..Viewer::blank()
        });
        Outcome::Done
    }

    /// Клавиши окон — документ разметки из самих меню (`tn_core::winmenu`).
    /// Собирается из `window_menus`, а не из карты клавиш: у пунктов-состояний в подписи уже
    /// стоит значение (`Кодировка: Windows-1251`), `✗` остаётся `✗`, и переназначенная клавиша
    /// едет в шпаргалку следом — подпись берётся из того же места.
    pub fn keys_sheet(&self) -> Vec<String> {
        let mut lines: Vec<String> = vec![
            "# Клавиши окон".to_string(),
            String::new(),
            "Пункт с `✗` — то, чего у нас пока нет: он виден в меню и не нажимается.".to_string(),
        ];
        let windows = [
            (tn_core::winmenu::WindowKind::Editor, "Окно правки (`F4`)"),
            (
                tn_core::winmenu::WindowKind::Viewer,
                "Окно просмотра (`F3`)",
            ),
        ];
        for (kind, title) in windows {
            lines.push(String::new());
            lines.push(format!("## {title}"));
            for menu in self.window_menus(kind) {
                lines.push(String::new());
                lines.push(format!("### {}", menu.title));
                lines.push(String::new());
                for item in &menu.items {
                    if item.separator {
                        continue;
                    }
                    let chord = crate::windowmenu::chord_label(&item.chord);
                    // Отметку переключателя (`✓ ` / два пробела) из шпаргалки убираем: лист
                    // печатается один раз, а состояние меняется — в нём только клавиши.
                    let plain = item
                        .label
                        .strip_prefix(crate::windowmenu::TOGGLE_ON)
                        .or_else(|| item.label.strip_prefix(crate::windowmenu::TOGGLE_OFF))
                        .or_else(|| item.label.strip_prefix(crate::windowmenu::RADIO_ON))
                        .or_else(|| item.label.strip_prefix(crate::windowmenu::RADIO_OFF))
                        .unwrap_or(&item.label);
                    let label = if item.missing {
                        format!("- ✗ {}", item.label)
                    } else {
                        match (item.state, chord.is_empty()) {
                            // Состояние: подпись уже с значением.
                            (true, _) => format!("- {}", item.label),
                            (false, false) => format!("- {plain} — {chord}"),
                            (false, true) => format!("- {plain}"),
                        }
                    };
                    lines.push(label);
                }
            }
        }
        lines
    }

    /// `Ctrl+G`: к строке (`12`) или к смещению (`0x1A40`). Смещение понимается только в
    /// hex-виде: в текстовом файле байт и строка — разные вещи, и молча прыгать нельзя.
    pub fn viewer_goto(&mut self, input: &str) -> Outcome {
        let text = input.trim();
        if text.is_empty() {
            return Outcome::Error("bad-line: empty".to_string());
        }
        let hex = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .or_else(|| text.strip_prefix('#'))
            .and_then(|digits| u64::from_str_radix(digits.trim(), 16).ok());
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if let Some(offset) = hex {
            if !viewer.binary() {
                return Outcome::Error("not-a-hex-view".to_string());
            }
            if offset >= viewer.bytes() {
                return Outcome::Error(format!(
                    "offset-out-of-range: 0x{offset:X} (0..0x{:X})",
                    viewer.bytes()
                ));
            }
            let per_line = dump_row_bytes(viewer.mode()) as u64;
            let line = (offset / per_line) as usize + 1;
            viewer.scroll_to(line, visible);
            return Outcome::Done;
        }
        match text.parse::<usize>() {
            Ok(line) if line >= 1 && line <= viewer.line_count() => {
                viewer.scroll_to(line, visible);
                Outcome::Done
            }
            Ok(line) => Outcome::Error(format!(
                "line-out-of-range: {line} (1..={})",
                viewer.line_count()
            )),
            Err(_) => Outcome::Error("bad-line: not-a-number".to_string()),
        }
    }

    /// `F`: дочитывать хвост растущего файла.
    pub fn viewer_toggle_follow(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        // `tail -f` для справки — бессмыслица: она не на диске и не растёт.
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        self.viewer_follow = !self.viewer_follow;
        if self.viewer_follow {
            self.viewer_to_edge(true);
            self.viewer_follow_tick();
        }
        Outcome::Done
    }

    /// `follow on|off`: включить или выключить дочитывание хвоста.
    pub fn viewer_set_follow(&mut self, follow: bool) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        if self.viewer_follow == follow {
            return Outcome::Done;
        }
        self.viewer_toggle_follow()
    }

    /// Один шаг «дочитывания»: файл вырос — перечитать и встать в конец.
    /// Сравнивается длина: `follow` нужен растущим логам, а они только добавляются. Уменьшился
    /// файл или сменил время — это уже не хвост, такой случай остаётся `F5` и баннеру «изменён».
    pub fn viewer_follow_tick(&mut self) -> bool {
        if !self.viewer_follow {
            return false;
        }
        let Some(viewer) = self.viewer.as_ref() else {
            return false;
        };
        let path = viewer.path().to_path_buf();
        let known = viewer.bytes();
        let now = std::fs::metadata(&path)
            .map(|meta| meta.len())
            .unwrap_or(known);
        if now <= known {
            return false;
        }
        if !matches!(self.viewer_reload(), Outcome::Done) {
            return false;
        }
        self.viewer_to_edge(true);
        true
    }

    pub(super) fn press_in_viewer(&mut self, text: &str) -> Option<Outcome> {
        // Каретка (`F6`) забирает стрелки и `Shift`-стрелки себе: без неё они, как
        // раньше, листают окно. `Shift-…` включает каретку сам — иначе выделять нечего.
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.cursor_on() || text.starts_with("shift-"))
            && let Some(outcome) = self.viewer_press_cursor(text)
        {
            return Some(outcome);
        }
        match text {
            "escape" | "esc" | "ctrl-w" => Some(self.viewer_escape()),
            // Текстовый курсор и выделение — как в Lister: `F6` включает каретку,
            // `Ctrl+A` выделяет весь текст, `Ctrl+C` кладёт выделение в буфер ОС.
            "f6" => Some(self.viewer_toggle_cursor()),
            "ctrl-a" => Some(self.viewer_select_all()),
            "n" => Some(self.viewer_next_match(1)),
            "shift-n" => Some(self.viewer_next_match(-1)),
            "f8" => Some(self.viewer_next_problem(1)),
            "shift-f8" => Some(self.viewer_next_problem(-1)),
            // Длинная строка без переноса уходит за край: эти две клавиши ведут
            // окно по горизонтали, как в первой версии.
            "alt-left" => Some(self.viewer_shift_horizontal(-4)),
            "alt-right" => Some(self.viewer_shift_horizontal(4)),
            "f5" => Some(self.viewer_reload()),
            // Каталог листается из окна: `N`/`P` уже заняты поиском (как в первой
            // версии), поэтому соседи по каталогу — `Ctrl+N`/`Ctrl+P`.
            "ctrl-n" => Some(self.viewer_step_file(1)),
            "ctrl-p" => Some(self.viewer_step_file(-1)),
            "ctrl-g" => Some(self.open_goto_line()),
            // Оглавление: список заголовков разметки (`Ctrl+J`, как в ghostwriter).
            "ctrl-j" => Some(self.open_outline()),
            // Справка: шпаргалка по Markdown в этом же окне, файл вернёт `Esc`.
            "f1" => Some(self.open_sheet(tn_core::help::Sheet::Markdown)),
            "ctrl-home" => Some(self.viewer_to_edge(false)),
            "ctrl-end" => Some(self.viewer_to_edge(true)),
            // `tail -f`: дочитывать хвост растущего файла. Клавиша `f` свободна:
            // буквы в просмотре не печатаются, поиск идёт через диалог.
            "f" => Some(self.viewer_toggle_follow()),
            "ctrl-shift-a" => Some(self.viewer_toggle_ansi()),
            // `F10` — меню этого окна: раскрыть текущий раздел или свернуть (стрелки и `Enter`
            // обрабатывает слой меню, `press_in_window_menu`).
            "f10" => Some(self.window_menu_toggle(tn_core::winmenu::WindowKind::Viewer)),
            // Кодировка по кругу — та же клавиша, что в правке (`Ctrl+E` там делает то же).
            "ctrl-e" => Some(self.viewer_cycle_encoding()),
            // Lister: «Переключить файл» — список просмотренных, «Копировать как текст» — в буфер.
            "f2" => Some(self.viewer_switch_file()),
            "ctrl-c" => Some(self.viewer_copy_text()),
            // Режимы «Вид → 1…5»; другие цифры окну не принадлежат.
            other => ViewerMode::from_key(other).map(|mode| self.viewer_set_mode(mode.id())),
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
    /// Сперва кэш (`tn_core::preview::PreviewCache`): тот же файл с той же меткой — без чтения и
    /// разбора. Промах читает как всегда: текст — `read_text_file`, двоичный — hex-дампом через
    /// `PagedFile`, картинка — карточкой.
    pub fn open_view_path(&mut self, path: &Path) -> Outcome {
        // Пока отдельное окно не сказало свою высоту, действует текстовый
        // экран: `F3` в TUI не должен зависеть от размера окна GPUI.
        self.text_rows[tn_core::winmenu::WindowKind::Viewer.index()] = None;
        // Открыли просмотр — следующая клавиша без приставки ему (`state.text.focus`).
        self.set_text_focus(Some(tn_core::winmenu::WindowKind::Viewer));
        // Правку просмотр не закрывает: в буфере может лежать несохранённое, а закрывать его молча
        // нельзя (находка G). Обратное можно — `open_edit_path` гасит просмотр, тот ничего не теряет.
        // Клавиши при двух окнах разведены `press_in` (находка B), поэтому «просмотр поверх правки»
        // безопасен. Открыли файл — справка больше не «под ним», возвращаться некуда.
        self.help_back = None;
        let key = match tn_fs::file_stamp(path) {
            Ok(stamp) => tn_core::preview::PreviewKey::of(path, stamp.len, stamp.modified),
            // Метки нет (файла нет, прав нет) — ключ без неё: читатель всё равно
            // ответит ошибкой, а кэш не должен врать про «тот же файл».
            Err(_) => tn_core::preview::PreviewKey::of(path, 0, None),
        };
        // Вид показа держится, пока открыт тот же файл (`F5`, смена режима, возврат из справки);
        // новый файл открывается в авто — как в Lister, где режим не переносится на соседа.
        let mode = self
            .viewer
            .as_ref()
            .filter(|viewer| viewer.builtin().is_none() && viewer.path() == path)
            .map_or(ViewerMode::Auto, |viewer| viewer.mode());
        // Выбранная кодировка и выбранный вид — не свойства файла: в кэш их не кладём и из кэша
        // не берём, иначе авто-показ взял бы чужую кодировку, а выбор — авто-данные.
        let plain = self.viewer_encoding.is_none() && mode == ViewerMode::Auto;
        let cached = plain.then(|| self.preview_cache.get(&key)).flatten();
        // Попадание по ключу (путь+размер+время) ещё не доказательство, что файл
        // тот же: замена целиком с теми же метками проходит ключ, но не идентичность.
        // Сверка здесь, у вызывающего: модель кэша в `tn-core` файлов не знает.
        let cached = cached.filter(|data| {
            matches!(
                (&data.identity, &Self::identity_of(path)),
                (Some(was), Some(now)) if was == now
            )
        });
        let data = match cached {
            Some(data) => data,
            None => match self.load_view_data(path, mode) {
                Ok(data) => {
                    if plain {
                        self.preview_cache.put(key, data.clone());
                    }
                    data
                }
                Err(outcome) => return outcome,
            },
        };
        // Markdown is a reading format: wrap prose on first opening. The existing
        // toggle remains available; it is the shared text-window setting.
        if data.markup.is_some() {
            self.text_wrap = true;
        }
        self.viewer = Some(data.into_viewer(path));
        // История просмотренных — для «Переключить файл»: последний открытый первым.
        self.view_history.retain(|seen| seen != path);
        self.view_history.insert(0, path.to_path_buf());
        self.view_history.truncate(VIEW_HISTORY_LIMIT);
        Outcome::Done
    }

    /// Прочитать файл для просмотра. Это единственное место, где `F3` трогает диск.
    fn load_view_data(&mut self, path: &Path, mode: ViewerMode) -> Result<ViewerData, Outcome> {
        let html = mode == ViewerMode::Html;
        // Картинка узнаётся по сигнатуре до чтения текста: иначе PNG открывался бы hex-дампом,
        // хотя это картинка (`fm-fs/src/preview.rs`, перенос). В авто и по выбору
        // («Графика»); в тексте, hex и «двоичном» картинка читается как любые байты. «Графика» на
        // не-картинке — честный отказ, а не пустое окно.
        if mode != ViewerMode::Text && mode != ViewerMode::Hex && mode != ViewerMode::Binary {
            match tn_fs::image_info(path) {
                Some(image) => return Ok(Self::image_data(path, image, mode)),
                None if mode == ViewerMode::Image => {
                    return Err(Outcome::Error(format!("not-an-image: {}", path.display())));
                }
                None => {}
            }
        }
        if mode == ViewerMode::Hex || mode == ViewerMode::Binary {
            return Self::binary_data(path, mode);
        }
        let read = match mode {
            // «Только текст»: двоичный файл читается как текст, NUL выбрасывается.
            ViewerMode::Text => {
                tn_fs::read_text_file_forced(path, VIEW_LIMIT, self.viewer_encoding)
            }
            _ => tn_fs::read_text_file_as(path, VIEW_LIMIT, self.viewer_encoding),
        };
        match read {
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
                        .unwrap_or(false)
                        && !html;
                let mut lines: Vec<String> = file.text.split('\n').map(str::to_string).collect();
                // «a\n» в просмотре — одна строка: последний пустой кусок это
                // перевод строки в конце файла, а не отдельная строка.
                if lines.last().is_some_and(String::is_empty) && lines.len() > 1 {
                    lines.pop();
                }
                // «HTML (без показа тегов)»: теги сняты, мнемоники развёрнуты — дальше это
                // обычный текст, без разметки Markdown и без раскраски логов.
                if html {
                    lines = tn_core::html::to_text(&file.text);
                }
                // `.md` разбирается как разметка (`tn_core::markdown`, перенос из
                // первой версии): заголовки, цитаты и код получают свой тон,
                // а показ идёт по `render` — маркеры скрыты.
                let markup = (!html && is_markdown(path)).then(|| tn_core::markdown::parse(&lines));
                let classes = match markup.as_ref() {
                    Some(markup) => markup
                        .iter()
                        .map(|line| tn_core::markdown::line_class(&line.kind))
                        .collect(),
                    None if html => vec![tn_core::highlight::LineClass::default(); lines.len()],
                    None => lines
                        .iter()
                        .map(|line| tn_core::highlight::classify(line, diff))
                        .collect(),
                };
                // ANSI первой версии: если в файле есть цвета и человек ещё не
                // трогал переключатель — показываем цветами, а не кашей из `\x1b`.
                let has_ansi = lines.iter().any(|line| tn_core::highlight::has_ansi(line));
                Ok(ViewerData {
                    lines,
                    classes,
                    markup,
                    bytes: file.size,
                    encoding: file.encoding,
                    line_ending: file.line_ending,
                    mixed: file.mixed,
                    truncated: file.truncated,
                    binary: false,
                    image: None,
                    stamp: Some(file.stamp),
                    identity: Self::identity_of(path),
                    has_ansi,
                    mode,
                    trailing_newline: file.text.ends_with('\n'),
                })
            }
            // Двоичный файл — не отказ, а другой вид: hex-дамп, как в первой версии (в «Только
            // текст» сюда не попадают: forced-чтение двоичным не считает).
            Err(tn_fs::FsError::NotText { path }) => Self::binary_data(&path, mode),
            Err(error) => {
                self.stats.errors += 1;
                Err(Outcome::Error(error.wire()))
            }
        }
    }

    /// Карточка картинки: формат, размеры, размер файла — сама картинка рисуется окном.
    fn image_data(path: &Path, image: tn_fs::ImageInfo, mode: ViewerMode) -> ViewerData {
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let mut lines = vec![format!("{} — {}", image.label(), path.display())];
        lines.push(String::new());
        lines.push("Картинка: окно рисует файл целиком, вписанным в окно.".to_string());
        lines.push("Здесь — формат, размеры и размер файла; в текстовом".to_string());
        lines.push("протоколе самой картинки нет.".to_string());
        lines.push(format!("файл: {size} Б"));
        let classes = vec![tn_core::highlight::LineClass::default(); lines.len()];
        ViewerData {
            classes,
            lines,
            image: Some(image),
            ..Self::stub_data(path, size, mode)
        }
    }

    /// Идентичность элемента по пути сейчас: им кэш отличает «тот же файл»
    /// от «файл с теми же метками на том же пути».
    fn identity_of(path: &Path) -> Option<tn_fs::ops::FileId> {
        tn_fs::ops::snapshot(path).ok().map(|shot| shot.id)
    }

    /// Двоичные данные для hex-дампа и «двоичного» вида: строки читаются окнами байт (`PagedFile`),
    /// поэтому здесь только размер и метка. Исчезнувший файл — отказ открытия, а не
    /// пустой успешный просмотр размером ноль.
    fn binary_data(path: &Path, mode: ViewerMode) -> Result<ViewerData, Outcome> {
        let size = std::fs::metadata(path)
            .map(|meta| meta.len())
            .map_err(|error| Outcome::Error(tn_fs::FsError::from_io(&error, path).wire()))?;
        Ok(Self::stub_data(path, size, mode))
    }

    /// Общий костяк данных без строк: разметки и текста нет, метка файла одна на оба вида.
    fn stub_data(path: &Path, size: u64, mode: ViewerMode) -> ViewerData {
        ViewerData {
            lines: Vec::new(),
            classes: Vec::new(),
            markup: None,
            bytes: size,
            encoding: tn_fs::TextEncoding::Utf8,
            line_ending: tn_fs::LineEnding::Lf,
            mixed: false,
            truncated: false,
            binary: true,
            image: None,
            stamp: tn_fs::file_stamp(path).ok(),
            identity: Self::identity_of(path),
            has_ansi: false,
            mode,
            trailing_newline: false,
        }
    }

    /// Кодировка просмотра, выбранная человеком: `None` — автоопределение.
    pub fn viewer_chosen_encoding(&self) -> Option<tn_fs::TextEncoding> {
        self.viewer_encoding
    }

    /// Выбрать кодировку просмотра: `auto` — определять заново при каждом чтении, иначе — данная,
    /// пока человек не выберет другую (как кодовая страница в Lister: держится и для соседних
    /// файлов, и для `F5`). Открытый файл перечитывается сразу — той же дверью, что `F5`, поэтому
    /// место и поиск сохраняются. Справка кодировки не имеет — честный отказ, как у follow.
    pub fn viewer_set_encoding(&mut self, name: &str) -> Outcome {
        let Some(encoding) = parse_encoding_choice(name) else {
            return Outcome::Error(format!("unknown-encoding: {name}"));
        };
        if let Some(viewer) = self.viewer.as_ref()
            && viewer.builtin().is_some()
        {
            return Outcome::Error("help-not-a-file".to_string());
        }
        self.viewer_encoding = encoding;
        if self.viewer.is_some() {
            return self.viewer_reload();
        }
        Outcome::Done
    }

    /// Следующая кодировка по кругу (`Ctrl+E`, как в правке): после последнего декодера — снова
    /// авто, чтобы `●` вернулся на «Настроенная для текущего шрифта».
    pub fn viewer_cycle_encoding(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        let all = tn_fs::TextEncoding::ALL;
        let next = match self.viewer_encoding {
            None => all[0],
            Some(current) => all
                .iter()
                .position(|encoding| *encoding == current)
                .and_then(|index| all.get(index + 1))
                .copied()
                .unwrap_or(tn_fs::TextEncoding::Utf8),
        };
        // После последней страницы — авто: `viewer_encoding` сбрасывается, а не идёт по кругу.
        let last = self
            .viewer_encoding
            .is_some_and(|current| Some(current) == all.last().copied());
        if last {
            return self.viewer_set_encoding("auto");
        }
        self.viewer_set_encoding(next.label())
    }

    /// Вид показа: `auto`, `text`, `binary`, `hex`, `image`, `html` («Вид → 1…5»). Открытый файл
    /// перечитывается тем же путём, что `F5` (место и поиск сохраняются); «Графика» на не-картинке
    /// и любой режим у справки — честный отказ. Режим держится, пока открыт тот же файл.
    pub fn viewer_set_mode(&mut self, name: &str) -> Outcome {
        let Some(mode) = ViewerMode::parse(name) else {
            return Outcome::Error(format!("unknown-mode: {name}"));
        };
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        if mode == ViewerMode::Image && tn_fs::image_info(viewer.path()).is_none() {
            return Outcome::Error(format!("not-an-image: {}", viewer.path().display()));
        }
        let previous = viewer.mode;
        if previous == mode {
            return Outcome::Done;
        }
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.mode = mode;
        }
        let outcome = self.viewer_reload();
        if !matches!(outcome, Outcome::Done) {
            // Перечитать не вышло — окно осталось с прежним содержимым, и режим его честно называет.
            if let Some(viewer) = self.viewer.as_mut() {
                viewer.mode = previous;
            }
        }
        outcome
    }

    /// Вид показа, который знает `state` и меню.
    pub fn viewer_mode(&self) -> ViewerMode {
        self.viewer
            .as_ref()
            .map_or(ViewerMode::Auto, |viewer| viewer.mode)
    }

    /// «Копировать как текст» (`Ctrl+C` в просмотре): выделение — в системный буфер.
    /// Без выделения копируется показанный текст целиком, как раньше (до предела просмотра);
    /// hex и «двоичный» — видимые строки дампа (весь дамп большого файла в буфер не кладём);
    /// картинка и справка — их карточка.
    pub fn viewer_copy_text(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        let text = match viewer.selected_text() {
            Some(text) if !text.is_empty() => text,
            _ if viewer.binary() && viewer.image.is_none() => {
                let visible = self.viewer_rows_count();
                viewer
                    .rows(
                        visible,
                        self.text_wrap,
                        self.text_cols_count(tn_core::winmenu::WindowKind::Viewer),
                    )
                    .iter()
                    .map(|row| row.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            _ => viewer.plain_text(),
        };
        if text.is_empty() {
            return Outcome::Error("nothing-to-copy".to_string());
        }
        self.system_write("viewer-copy", 1, text)
    }

    /// `F6`: показать/убрать текстовый курсор (как в Lister). У разметки и hex курсора нет.
    pub fn viewer_toggle_cursor(&mut self) -> Outcome {
        // При переносе строки каретка и куски выделения разъезжаются с тем, что
        // видно; честнее отказать, чем рисовать подсветку не там (как `Alt+→`).
        // Выключить уже включённую каретку перенос не мешает.
        let turning_off = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.cursor_on());
        if self.text_wrap
            && !turning_off
            && !self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.markup.is_some() && !viewer.raw)
        {
            return Outcome::Error("wrap-on".to_string());
        }
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if !viewer.toggle_cursor() {
            return Outcome::Error("no-text-cursor".to_string());
        }
        viewer.follow_cursor(visible);
        Outcome::Done
    }

    /// `view cursor on|off`: каретка не переключается вслепую, а ставится в нужное
    /// состояние — дверь для агента и для кнопки в окне (`F3-13`).
    pub fn viewer_set_cursor(&mut self, on: bool) -> Outcome {
        let already = self.viewer.as_ref().map(|viewer| viewer.cursor_on());
        match already {
            None => return Outcome::Error("no-viewer".to_string()),
            Some(state) if state == on => return Outcome::Done,
            Some(_) => self.viewer_toggle_cursor(),
        }
    }

    /// `Ctrl+A` в просмотре: выделить весь текст. Каретка включается сама — иначе
    /// выделение было бы нечем снять и не от чего тянуть.
    pub fn viewer_select_all(&mut self) -> Outcome {
        if self.text_wrap
            && !self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.markup.is_some() && !viewer.raw)
        {
            return Outcome::Error("wrap-on".to_string());
        }
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if !viewer.select_all() {
            return Outcome::Error("no-text-cursor".to_string());
        }
        viewer.follow_cursor(visible);
        Outcome::Done
    }

    /// Снять выделение в просмотре; `Esc` при выделении делает это, а не закрывает окно.
    pub fn viewer_clear_selection(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if !viewer.clear_selection() {
            return Outcome::Error("nothing-selected".to_string());
        }
        Outcome::Done
    }

    /// Клик мышью в тексте просмотра — та же дверь, что у правки: каретка включается сама,
    /// `1` клик ставит точку, `2` берёт слово, `3` — логическую строку. Разряд запоминается
    /// для протяжки: иначе мышью в `F3` можно было выделить только по знаку.
    pub fn viewer_pointer_click(&mut self, row: usize, col: usize, clicks: usize) -> Outcome {
        if self.text_wrap
            && !self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.markup.is_some() && !viewer.raw)
        {
            return Outcome::Error("wrap-on".to_string());
        }
        self.text_granularity = tn_core::edit::Granularity::from_clicks(clicks);
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let granularity = self.text_granularity;
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if !viewer.pointer_down(row, col, granularity) {
            // Картинка и пустая строка: каретка встала (или её нет вовсе) — это не ошибка
            // клика, выделения просто нет.
            if viewer.raw || viewer.markup.is_none() {
                viewer.follow_cursor(visible);
            }
            return Outcome::Done;
        }
        if viewer.raw || viewer.markup.is_none() {
            viewer.follow_cursor(visible);
        }
        Outcome::Done
    }

    /// Протяжка мышью в просмотре: каретка за курсором, якорь на месте нажатия, разряд —
    /// от последнего клика (`1` знак, `2` слово, `3` строка).
    pub fn viewer_pointer_drag(&mut self, row: usize, col: usize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let granularity = self.text_granularity;
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        viewer.pointer_drag(row, col, granularity);
        if viewer.raw || viewer.markup.is_none() {
            viewer.follow_cursor(visible);
        }
        Outcome::Done
    }

    /// Слово под выделением и подпись счётчика — футеру и `state`.
    pub fn viewer_word(&self) -> Option<(String, Vec<(usize, usize)>)> {
        let viewer = self.viewer.as_ref()?;
        let word = viewer.selected_word()?.to_string();
        Some((word, viewer.word_matches().to_vec()))
    }

    /// Строки для рисок на треке просмотра: совпадения поиска без повторов.
    pub fn viewer_track_lines(&self) -> Vec<usize> {
        self.viewer
            .as_ref()
            .map(|viewer| viewer.track_lines())
            .unwrap_or_default()
    }

    /// Протяжка мышью ушла за край окна: прокрутить на строку и дотянуть выделение
    /// До крайней видимой строки. Состояние «тянем» — в модели, поэтому
    /// окно зовёт эту дверь, а не считает само, чья это протяжка.
    pub fn viewer_auto_scroll(&mut self, direction: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let granularity = self.text_granularity;
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if !viewer.dragging() {
            return Outcome::Error("not-dragging".to_string());
        }
        if !viewer.pointer_drag_overflow(direction, visible, granularity) {
            return Outcome::Error("no-scroll".to_string());
        }
        Outcome::Done
    }

    /// `Ctrl+J` в колонку: оглавление слева от текста. Флаг — модели,
    /// список заголовков тот же, что у списка `Ctrl+J`; второй арифметики нет.
    pub fn toggle_outline_column(&mut self) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        self.viewer_outline_column = !self.viewer_outline_column;
        Outcome::Done
    }

    /// Колонка оглавления явно: `view outline-column on|off` и любая другая дверь, которой
    /// нужно состояние, а не переключение. Кнопка в шапке зовёт `toggle_outline_column` —
    /// флаг один, дверей две, расходятся они только способом (I16).
    pub fn viewer_outline_column_set(&mut self, on: bool) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        self.viewer_outline_column = on;
        Outcome::Done
    }

    /// Колонка оглавления: видима ли и что в ней. `None` — просмотра нет.
    pub fn viewer_outline_column(&self) -> bool {
        self.viewer_outline_column
    }

    /// Строки колонки оглавления: `(номер строки с единицы, уровень, подпись)`.
    pub fn viewer_outline_rows(&self) -> Vec<(usize, u8, String)> {
        self.viewer_outline()
            .into_iter()
            .map(|heading| (heading.line, heading.level, heading.text))
            .collect()
    }

    /// Клавиши каретки просмотра: `Shift` тянет выделение, без `Shift` — просто движение.
    fn viewer_press_cursor(&mut self, text: &str) -> Option<Outcome> {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let (extend, key) = match text.strip_prefix("shift-") {
            Some(key) => (true, key),
            None => (false, text),
        };
        // Только клавиши каретки: `Shift+F8`/`Shift+N` — поиск, а не повод
        // включить курсор боком.
        if !matches!(
            key,
            "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown"
        ) {
            return None;
        }
        let viewer = self.viewer.as_mut()?;
        if extend && !viewer.cursor_on() {
            // `Shift` включает каретку: выделять без неё нечего.
            if !viewer.toggle_cursor() {
                return None;
            }
        }
        if extend {
            viewer.start_selection();
        }
        if !viewer.move_caret(key, visible.max(1)) {
            return None;
        }
        if !extend {
            viewer.clear_selection();
        }
        viewer.follow_cursor(visible);
        viewer.refresh_word_matches();
        Some(Outcome::Done)
    }

    /// `Esc` в просмотре: сперва снимает выделение, потом выключает каретку и только
    /// третьим нажатием закрывает окно — как в правке, где выделение старше закрытия.
    fn viewer_escape(&mut self) -> Outcome {
        // `Esc` в просмотре — выход сразу, как `Ctrl+W` и как у Lister в TC.
        // Было в три шага (выделение → каретка → окно): в GUI окно открывается
        // с кареткой, поэтому первый `Esc` всегда умирал на ней, окно прыгало
        // к ней в начало файла, а выход требовал второго нажатия (человек с
        // живой машины). Выделение и каретка живут только в этом окне и умирают
        // вместе с ним; внутренние слои (`F1`-шпарка внутри `viewer_close`,
        // диалоги, меню, полоса поиска) по-прежнему забирают клавишу раньше.
        self.viewer_close()
    }

    /// «Переключить файл» (`F2`): список просмотренных файлов, последний — первым. Выбор —
    /// та же дверь, что `F3` по пути; у списка курсор стоит на текущем файле.
    pub fn viewer_switch_file(&mut self) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        let current = self.viewer.as_ref().map(|viewer| viewer.path());
        let items: Vec<String> = self
            .view_history
            .iter()
            .map(|path| {
                if current == Some(path.as_path()) {
                    format!("● {}", path.display())
                } else {
                    path.display().to_string()
                }
            })
            .collect();
        if items.is_empty() {
            return Outcome::Error("no-viewed-files".to_string());
        }
        self.pending_pick = Some(PickAction::ViewFile);
        self.dialog_open(Dialog::pick("Переключить файл", items, None))
    }

    /// «Другая кодировка» — список всех декодеров и авто, текущий помечен.
    pub fn open_encoding_list(&mut self) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        let current = self.viewer_chosen_encoding();
        let mut items: Vec<String> = tn_fs::TextEncoding::ALL
            .iter()
            .map(|encoding| encoding.label().to_string())
            .collect();
        items.push("auto — настроенная для текущего шрифта".to_string());
        let items: Vec<String> = items
            .into_iter()
            .map(|item| {
                let name = item.split(" — ").next().unwrap_or(&item).to_string();
                match current {
                    Some(encoding) if encoding.label() == name => format!("● {item}"),
                    None if name == "auto" => format!("● {item}"),
                    _ => item,
                }
            })
            .collect();
        self.pending_pick = Some(PickAction::ViewerEncoding);
        self.dialog_open(Dialog::pick("Кодировка", items, None))
    }

    /// «Сохранить как…» — диалог с путём нового файла, открытым с текущим пути.
    pub fn open_save_view_as(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        self.dialog_open(Dialog::save_view_as(viewer.path()))
    }

    /// Записать показанное под новым именем: текст (в том числе HTML без тегов) — в кодировке и
    /// с концами строк файла; hex, «двоичный» и картинка — байты файла как есть. Существующий файл
    /// не затирается (`already-exists`), запись — тем же путём, что сохранение правки.
    pub fn viewer_save_as(&mut self, target: &Path) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        if target.as_os_str().is_empty() {
            return Outcome::Error("bad-path: empty".to_string());
        }
        if target.exists() {
            return Outcome::Error(
                tn_fs::FsError::AlreadyExists {
                    path: target.to_path_buf(),
                }
                .wire(),
            );
        }
        let source = viewer.path().to_path_buf();
        let result = if viewer.binary() {
            tn_fs::copy_file_as(&source, target)
        } else {
            // Как и «Сохранить как…» в правке: новый файл, а не замена появившегося
            tn_fs::write_text_file_new(
                target,
                &viewer.plain_text(),
                viewer.encoding(),
                viewer.line_ending(),
            )
            .map(|written| written.warnings)
        };
        match result {
            Ok(warnings) => {
                // Каталог под окном мог смениться — панели перечитываются, как после любой записи.
                self.refresh_both();
                if let Some(dialog) = crate::editor::save_warning_dialog(&warnings, false) {
                    return self.dialog_open(dialog);
                }
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(error.wire())
            }
        }
    }

    pub fn viewer(&self) -> Option<&Viewer> {
        self.viewer.as_ref()
    }

    /// Заголовок просмотра: путь, кодировка, концы строк, размер — всё, что
    /// человеку нужно знать про показанное.
    pub fn viewer_title(&self) -> Option<String> {
        // Шапка печатается из снимка модели — того же, что уходит в `state` (`F4-19`).
        Some(
            self.text_header(tn_core::winmenu::WindowKind::Viewer)?
                .title(),
        )
    }

    /// Картинка в просмотре: путь и формат с размерами — окно рисует её саму,
    /// а не hex-дамп. `None` — обычный файл (текст или двоичный).
    pub fn viewer_image(&self) -> Option<(&std::path::Path, &tn_fs::ImageInfo)> {
        let viewer = self.viewer.as_ref()?;
        let info = viewer.image.as_ref()?;
        Some((viewer.path(), info))
    }

    /// The first visible fragment within its source line.
    pub fn viewer_top_fragment(&self) -> usize {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let Some(viewer) = self.viewer.as_ref() else {
            return 0;
        };
        if viewer.raw || viewer.markup.is_none() {
            return 0;
        }
        viewer.ensure_markdown_layout(self.text_wrap, self.text_cols_count(kind));
        let cache = viewer.markdown_layout.borrow();
        let line = viewer.scroll();
        let height = cache
            .as_ref()
            .and_then(|layout| {
                Some(
                    layout
                        .starts
                        .get(line + 1)?
                        .saturating_sub(*layout.starts.get(line)?),
                )
            })
            .unwrap_or(1);
        viewer
            .markdown_top_fragment(line)
            .min(height.saturating_sub(1))
    }

    /// Map displayed character boundaries to the full rendered source row.
    pub fn viewer_fragment_columns(&self, source: usize, fragment: usize) -> Vec<usize> {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let cols = self.text_cols_count(kind).max(1);
        let Some(viewer) = self.viewer.as_ref() else {
            return Vec::new();
        };
        let Some(line) = viewer
            .markup
            .as_ref()
            .filter(|_| !viewer.raw)
            .and_then(|m| m.get(source))
        else {
            return Vec::new();
        };
        if let tn_core::markdown::MarkdownKind::TableRow {
            cells,
            widths,
            header,
        } = &line.kind
        {
            let parts = tn_core::markdown::render_table_row_fit(cells, widths, *header, cols);
            let mut offsets = vec![0usize; widths.len()];
            let mut base = vec![0usize; widths.len()];
            let mut pos = 2usize;
            for (i, width) in widths.iter().enumerate() {
                base[i] = pos;
                pos += width + 3;
            }
            for (part_no, part) in parts.iter().enumerate().take(fragment.saturating_add(1)) {
                let mut map = vec![base.first().copied().unwrap_or(0); 2];
                let mut last = 0usize;
                for (i, run) in part.runs.iter().skip(1).step_by(2).enumerate() {
                    if i >= widths.len() {
                        break;
                    }
                    let cell = cells.get(i).map(String::as_str).unwrap_or("");
                    let piece = run.text.trim_end();
                    let remainder: String = cell.chars().skip(offsets[i]).collect();
                    let advance = if piece.is_empty() {
                        0
                    } else {
                        remainder
                            .find(piece)
                            .map(|byte| remainder[..byte].chars().count())
                            .unwrap_or(0)
                    };
                    let start = offsets[i].saturating_add(advance).min(cell.chars().count());
                    let piece_len = piece.chars().count();
                    let len = run.text.chars().count();
                    for col in 0..len {
                        map.push(base[i] + (start + col.min(piece_len)).min(cell.chars().count()));
                    }
                    last = base[i] + (start + piece_len).min(cell.chars().count());
                    offsets[i] = (start + piece_len).min(cell.chars().count());
                    let sep = if i + 1 == widths.len() { 2 } else { 3 };
                    for _ in 0..sep {
                        map.push(last);
                    }
                }
                map.push(last);
                if part_no == fragment {
                    return map;
                }
            }
            return Vec::new();
        }
        let text = tn_core::markdown::render(line).text;
        let len = text.chars().count();
        let start = if self.text_wrap {
            fragment.saturating_mul(cols).min(len)
        } else {
            viewer.hscroll().min(len)
        };
        let visible = if self.text_wrap {
            cols.min(len - start)
        } else {
            len - start
        };
        (start..=start + visible).collect()
    }

    /// Kind of a source row, for the GUI's native table presentation.
    pub fn viewer_markdown_kind(
        &self,
        source_line: usize,
    ) -> Option<&tn_core::markdown::MarkdownKind> {
        let viewer = self.viewer.as_ref()?;
        if viewer.raw {
            return None;
        }
        viewer
            .markup
            .as_ref()?
            .get(source_line)
            .map(|line| &line.kind)
    }

    pub fn viewer_rows(&self) -> Vec<ViewerRow> {
        match self.viewer.as_ref() {
            Some(viewer) => {
                // Перенос и ширина — состояние модели, поэтому строки считаются здесь,
                // а не в окне: `view`, `frame` и GPUI получают один и тот же материал.
                let mut rows = viewer.rows(
                    self.text_rows_count(tn_core::winmenu::WindowKind::Viewer),
                    self.text_wrap,
                    self.text_cols_count(tn_core::winmenu::WindowKind::Viewer),
                );
                // Невидимые символы — из модели (`text_specials`), а не из окна: и TUI,
                // и GPUI рисуют эти же строки (`F4-19`).
                if self.text_specials {
                    for row in &mut rows {
                        row.text = self.specials_text(&row.text);
                    }
                }
                rows
            }
            None => Vec::new(),
        }
    }

    /// Видимые строки просмотра с номером строки файла (у hex — смещение) —
    /// единственный вход для мыши (`view click`/`view drag`) и для паритета.
    ///
    /// `None` — строка, у которой номера нет: продолжение перенесённой строки
    /// (та же строка файла, что у предыдущей видимой), карточка картинки, «файл
    /// пуст» и пояснение «показано начало». Угадывать номер по позиции здесь
    /// нельзя: при переносе видимых строк больше, чем строк файла.
    pub fn viewer_row_list(&self) -> Vec<(Option<usize>, String)> {
        self.viewer_rows()
            .into_iter()
            .map(|row| {
                let number = row.number.trim();
                let line = if number.is_empty() {
                    None
                } else {
                    number.parse::<usize>().ok()
                };
                (line, row.text)
            })
            .collect()
    }

    /// Сколько строк текста видно в окне: отдельное окно говорит само (у каждого
    /// своё число — `F3` и `F4` разной высоты не перебивают друг друга),
    /// текстовый экран берёт строки панели минус заголовок.
    pub(super) fn text_rows_count(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        self.text_rows[kind.index()]
            .unwrap_or_else(|| self.window_rows.saturating_sub(1))
            .max(1)
    }

    /// Сколько строк файла видно в просмотре — сокращение для читаемости.
    fn viewer_rows_count(&self) -> usize {
        self.text_rows_count(tn_core::winmenu::WindowKind::Viewer)
    }

    /// Ширина окна текста в знаках: без неё перенос строк считать нечем.
    pub(super) fn text_cols_count(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        self.text_cols[kind.index()]
            .unwrap_or(DEFAULT_TEXT_COLS)
            .max(1)
    }

    /// Окно сообщает свою ширину: `view cols <n>`, `editor cols <n>` или настоящая ширина окна
    /// в GPUI. `None` возвращает умолчание.
    pub fn set_text_cols(&mut self, kind: tn_core::winmenu::WindowKind, cols: Option<usize>) {
        // Ширина — состояние модели: ею считается перенос, и она же уходит в `state`.
        self.text_cols[kind.index()] = cols.map(|cols| cols.clamp(1, 500));
    }

    /// Сколько знаков видно в окне текста — то же число, что уходит в окно и в `state`.
    pub fn text_cols(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        self.text_cols_count(kind)
    }

    /// Отдельное окно `F3`/`F4` сообщает, сколько строк текста оно вмещает.
    /// `None` возвращает текстовому экрану прежнее правило (`window_rows - 1`).
    pub fn set_text_rows(&mut self, kind: tn_core::winmenu::WindowKind, rows: Option<usize>) {
        self.text_rows[kind.index()] = rows.map(|rows| rows.clamp(1, 500));
    }

    /// Сокращение для окна просмотра: его высота.
    pub fn set_viewer_rows(&mut self, rows: Option<usize>) {
        self.set_text_rows(tn_core::winmenu::WindowKind::Viewer, rows);
    }

    /// Сколько строк сейчас считается видимыми в окне. Нужно окну, чтобы не
    /// обновлять модель, когда число не изменилось.
    pub fn text_capacity(&self, kind: tn_core::winmenu::WindowKind) -> usize {
        self.text_rows_count(kind)
    }

    /// Сокращение для окна просмотра.
    pub fn viewer_capacity(&self) -> usize {
        self.viewer_rows_count()
    }

    pub fn viewer_scroll(&mut self, delta: isize) -> Outcome {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let visible = self.text_rows_count(kind);
        let cols = self.text_cols_count(kind);
        let wrap = self.text_wrap;
        match self.viewer.as_mut() {
            Some(viewer) => {
                if viewer.markup.is_some() && !viewer.raw {
                    let (_, top) = viewer.visual_metrics(wrap, cols);
                    let next = top.saturating_add_signed(delta);
                    viewer.set_visual_top(next, visible, wrap, cols);
                } else {
                    viewer.scroll_by(delta, visible);
                }
                Outcome::Done
            }
            None => Outcome::Error("no-viewer".to_string()),
        }
    }

    /// Total visual rows and visual top for the scrollbar; source positions are unchanged.
    pub fn viewer_visual_metrics(&self) -> (usize, usize) {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        self.viewer
            .as_ref()
            .map(|viewer| viewer.visual_metrics(self.text_wrap, self.text_cols_count(kind)))
            .unwrap_or((0, 0))
    }

    /// Map a zero-based source line to its first visual row for scrollbar marks.
    pub fn viewer_visual_line(&self, line: usize) -> usize {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let Some(viewer) = self.viewer.as_ref() else {
            return line;
        };
        if viewer.raw || viewer.markup.is_none() {
            return line;
        }
        viewer.ensure_markdown_layout(self.text_wrap, self.text_cols_count(kind));
        let cache = viewer.markdown_layout.borrow();
        cache
            .as_ref()
            .and_then(|layout| layout.starts.get(line).copied())
            .unwrap_or(line)
    }

    /// Положение ползунка: доля его хода от нуля до единицы.
    pub fn viewer_scroll_fraction(&mut self, fraction: f64) -> Outcome {
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let visible = self.text_rows_count(kind);
        let cols = self.text_cols_count(kind);
        let wrap = self.text_wrap;
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        let (total, _) = viewer.visual_metrics(wrap, cols);
        let Some(top) = tn_core::textwin::scroll_for_fraction(total, visible, fraction) else {
            return Outcome::Error("invalid-scroll-fraction".to_string());
        };
        if viewer.markup.is_some() && !viewer.raw {
            viewer.set_visual_top(top, visible, wrap, cols);
        } else {
            viewer.window.set_scroll(top);
        }
        Outcome::Done
    }

    /// `Alt+←`/`Alt+→`: сдвиг окна просмотра по горизонтали.
    /// Только без переноса: при переносе строка ломается по краю, и сдвиг срезал бы её начало,
    /// показывая середину вместо целого.
    /// `Alt+←`/`Alt+→` в правке: сдвиг появляется у неё впервые. Правило то же, что
    /// у просмотра: при переносе сдвиг не нужен — строка уже сломана по краю.
    pub fn editor_shift_horizontal(&mut self, delta: isize) -> Outcome {
        if self.text_wrap {
            return Outcome::Error("wrap-on".to_string());
        }
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let widest = editor.widest_line();
        if editor.shift_horizontal(delta, widest) {
            Outcome::Done
        } else {
            Outcome::Error("no-shift".to_string())
        }
    }

    pub fn viewer_shift_horizontal(&mut self, delta: isize) -> Outcome {
        if self.text_wrap {
            return Outcome::Error("wrap-on".to_string());
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.binary() || viewer.image.is_some() {
            return Outcome::Error("not-a-text-file".to_string());
        }
        if viewer.shift_horizontal(delta) {
            Outcome::Done
        } else {
            Outcome::Error("edge-of-line".to_string())
        }
    }

    /// Поиск в просмотре: все совпадения, текущее — первое.
    pub fn viewer_search(&mut self, query: &str) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.binary() {
            return Outcome::Error("binary-file".to_string());
        }
        if query.is_empty() {
            viewer.clear_search();
            return Outcome::Done;
        }
        match viewer.search(query) {
            Some(_) => {
                if let Some(line) = viewer.window.first_match().map(|(row, _)| row + 1) {
                    viewer.scroll_to(line, visible);
                }
                Outcome::Done
            }
            None => Outcome::Error("no-match".to_string()),
        }
    }

    /// Следующее (`n`) или предыдущее (`N`) совпадение.
    pub fn viewer_next_match(&mut self, delta: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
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
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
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
        self.viewer
            .as_ref()
            .is_some_and(|viewer| viewer.has_markup())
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
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        let last = viewer.line_count().max(1);
        if line == 0 || line > last {
            return Outcome::Error(format!("line-out-of-range: {line} (1..={last})"));
        }
        // `scroll_to` принимает номер строки **с единицы** и сам вычитает
        // единицу — второй раз этого делать нельзя: переход вставал на строку
        // выше, чем `view goto` (аудит, находка E).
        viewer.scroll_to(line, visible);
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
        self.watch_text_now(tn_core::winmenu::WindowKind::Viewer)
    }

    /// Тот же опрос, но не чаще `WATCH_EVERY`: его двигает кадр.
    pub fn poll_viewer_watch(&mut self) -> bool {
        self.poll_text_watch(tn_core::winmenu::WindowKind::Viewer)
    }

    /// «Игнорировать» в баннере просмотра — та же дверь, что у правки:
    /// метка файла на диске становится точкой отсчёта, окно остаётся как было.
    pub fn viewer_ignore_external_change(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_mut() else {
            return Outcome::Error("no-viewer".to_string());
        };
        if viewer.builtin().is_some() {
            return Outcome::Error("help-not-a-file".to_string());
        }
        let stamp = tn_fs::file_stamp(viewer.path()).ok();
        viewer.window.ignore_stamp(stamp);
        viewer.external_change = false;
        Outcome::Done
    }

    /// `F5` в просмотре: перечитать файл с диска, сохранив место чтения.
    /// Правок здесь нет, поэтому «несохранённого» не бывает — перечитываем сразу. Место и число
    /// видимых строк возвращаются на прежнее, иначе большой лог отбрасывал бы человека в начало.
    pub fn viewer_reload(&mut self) -> Outcome {
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Error("no-viewer".to_string());
        };
        // Справка не читается с диска: `F5` собирает её заново из тех же данных
        // (меню могло измениться — сменилась кодировка, концы строк, режим).
        if let Some(sheet) = viewer.builtin() {
            let scroll = viewer.scroll();
            let outcome = self.open_sheet(sheet);
            let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
            let last = self
                .viewer
                .as_ref()
                .map(|viewer| viewer.line_count().saturating_sub(visible))
                .unwrap_or(0);
            if let Some(viewer) = self.viewer.as_mut() {
                viewer.window.set_scroll(scroll.min(last));
            }
            return outcome;
        }
        let path = viewer.window.path().to_path_buf();
        let scroll = viewer.scroll();
        // Выбор человека и найденный запрос — часть состояния просмотра, а не
        // файла: `F5` не должен возвращать цвета и забывать «найдено 3/7».
        let ansi = viewer.ansi();
        let ansi_touched = viewer.ansi_touched;
        let raw = viewer.raw();
        let query = viewer.query().to_string();
        let current = viewer.window.current;
        let existing_rows = self.text_rows[tn_core::winmenu::WindowKind::Viewer.index()];
        let outcome = self.open_view_path(&path);
        if !matches!(outcome, Outcome::Done) {
            return outcome;
        }
        self.set_text_rows(tn_core::winmenu::WindowKind::Viewer, existing_rows);
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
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
                if let (Some(index), Some(last)) =
                    (current, viewer.window.matches.len().checked_sub(1))
                {
                    viewer.window.current = Some(index.min(last));
                }
            }
            // Место чтения — это смещение, а не номер строки: `scroll_to`
            // центрирует цель, здесь нужен ровно прежний верх окна.
            let last = viewer.line_count().saturating_sub(visible);
            viewer.window.set_scroll(scroll.min(last));
            viewer.external_change = false;
        }
        Outcome::Done
    }

    pub fn viewer_close(&mut self) -> Outcome {
        if self.viewer.is_none() {
            return Outcome::Error("no-viewer".to_string());
        }
        // `Esc` в справке закрывает справку, а не окно: под ней был файл, и
        // терять место чтения из-за `F1` нельзя.
        let sheet_open = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.builtin().is_some());
        if sheet_open && let Some(back) = self.help_back.take() {
            self.viewer = Some(*back);
            self.set_viewer_rows(None);
            return Outcome::Done;
        }
        self.help_back = None;
        self.viewer_follow = false;
        self.viewer = None;
        self.set_viewer_rows(None);
        // Фокус уходит правке, если она открыта, — иначе клавише некуда идти.
        self.set_text_focus(
            self.editor
                .is_some()
                .then_some(tn_core::winmenu::WindowKind::Editor),
        );
        let _ = self.window_menu_close(tn_core::winmenu::WindowKind::Viewer);
        Outcome::Done
    }

    /// Экран просмотра (`F3`) для протокола: заголовок, видимые строки, подсказка.
    pub fn render_viewer(&self) -> String {
        let Some(viewer) = self.viewer.as_ref() else {
            return "none\n".to_string();
        };
        // Текстовый экран — не окно: цветов в нём нет, а управляющие байты
        // ломали бы кадр. Цвета показывает окно (`Ctrl+Shift+A`), протокол
        // всегда отдаёт текст.
        let rows: Vec<String> = self
            .viewer_rows()
            .into_iter()
            .map(|row| {
                let text = tn_core::highlight::strip_ansi(&row.text);
                if row.number.is_empty() {
                    text
                } else {
                    format!("{}  {}", row.number, text)
                }
            })
            .collect();
        // Футер — из того же снимка модели, что шапка и `state` (`F4-19`).
        let kind = tn_core::winmenu::WindowKind::Viewer;
        let footer = self
            .text_header(kind)
            .map(|header| {
                // Свой хвост просмотра: у картинки содержимое видно только в окне,
                // у справки — это документ, а не файл, у остального — статистика документа.
                let extra = if viewer.is_image() {
                    "картинка: показана в окне".to_string()
                } else if viewer.builtin().is_some() {
                    viewer.stats_label()
                } else {
                    viewer.stats().short()
                };
                header.footer(tn_core::textwin::TextKind::Viewer, &extra)
            })
            .unwrap_or_else(|| "-- Esc закрыть".to_string());
        self.render_screen(TextScreen {
            title: self.viewer_title(),
            kind: tn_core::winmenu::WindowKind::Viewer,
            rows,
            footer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{picture, work_dir};

    fn shell_with_viewer(name: &str, contents: &[u8]) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        let path = dir.join("view.txt");
        std::fs::write(&path, contents).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        (shell, path)
    }

    #[test]
    fn track_fraction_uses_viewer_height_and_rejects_invalid_coordinates() {
        let text = (0..40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (mut shell, _) = shell_with_viewer("viewer-track", text.as_bytes());
        shell.set_viewer_rows(Some(10));
        shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(3));
        assert_eq!(shell.viewer_scroll_fraction(0.5), Outcome::Done);
        assert_eq!(shell.viewer().expect("открыт").scroll(), 15);
        assert_eq!(
            shell.viewer_scroll_fraction(f64::NAN),
            Outcome::Error("invalid-scroll-fraction".to_string())
        );
        assert_eq!(shell.viewer().expect("открыт").scroll(), 15);
        assert_eq!(shell.viewer_scroll_fraction(2.0), Outcome::Done);
        assert_eq!(shell.viewer().expect("открыт").scroll(), 30);
        assert_eq!(shell.viewer_scroll_fraction(-1.0), Outcome::Done);
        assert_eq!(shell.viewer().expect("открыт").scroll(), 0);
    }

    /// Соседи по каталогу: `Ctrl+N`/`Ctrl+P` листают файлы, а не панель.
    #[test]
    fn the_viewer_steps_through_the_files_of_the_pane() {
        let dir = work_dir("viewer-step");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), format!("{name}\n")).expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        let start = dir.join("a.txt");
        assert!(matches!(shell.open_view_path(&start), Outcome::Done));
        assert_eq!(shell.press("ctrl-n"), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("b.txt")),
            "следующий файл каталога"
        );
        assert_eq!(shell.press("ctrl-p"), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(start.clone())
        );
        // Дальше файлов нет — это ответ, а не молчание.
        assert_eq!(
            shell.press("ctrl-p"),
            Outcome::Error("no-previous-file".to_string())
        );
        // Курсор панели при этом не ездит: окно листает файлы, а не каталог.
        assert_eq!(shell.pane(shell.active()).cursor(), 0);
    }

    /// `Ctrl+G` в просмотре: строка — числом, смещение — в hex.
    #[test]
    fn goto_understands_a_line_and_a_hex_offset() {
        let digits: Vec<u8> = (0..1024u32).map(|byte| byte as u8).collect();
        let (mut shell, _path) = shell_with_viewer("viewer-goto-hex", &digits);
        assert!(
            shell
                .viewer()
                .map(|viewer| viewer.binary())
                .unwrap_or(false)
        );
        // Строка hex-дампа — шестнадцать байт: 0x200 — тридцать третья строка,
        // и окно уезжает вниз, а не остаётся на первой.
        assert_eq!(shell.viewer_goto("0x200"), Outcome::Done);
        let scroll = shell.viewer().map(|viewer| viewer.scroll()).unwrap_or(0);
        assert!(scroll > 0, "окно не уехало к смещению: {scroll}");
        assert!(scroll < 33, "цель выше видимой строки: {scroll}");
        // Ближнее смещение оставляет окно на месте.
        assert_eq!(shell.viewer_goto("0x0"), Outcome::Done);
        assert_eq!(shell.viewer().map(|viewer| viewer.scroll()), Some(0));
        assert_eq!(shell.viewer_goto("3"), Outcome::Done);
        assert!(matches!(
            shell.viewer_goto("0x100000"),
            Outcome::Error(ref error) if error.starts_with("offset-out-of-range")
        ));
        assert!(matches!(
            shell.viewer_goto("0"),
            Outcome::Error(ref error) if error.starts_with("line-out-of-range")
        ));
        assert_eq!(
            shell.viewer_goto("не число"),
            Outcome::Error("bad-line: not-a-number".to_string())
        );
        // В текстовом файле смещения нет: байт и строка — разные вещи.
        let mut many = String::new();
        for number in 1..=40 {
            many.push_str(&format!("строка {number}\n"));
        }
        let (mut shell, _path) = shell_with_viewer("viewer-goto-text", many.as_bytes());
        assert_eq!(
            shell.viewer_goto("0x10"),
            Outcome::Error("not-a-hex-view".to_string())
        );
        assert_eq!(shell.viewer_goto("30"), Outcome::Done);
        let scroll = shell.viewer().map(|viewer| viewer.scroll()).unwrap_or(0);
        assert!(
            scroll > 0 && scroll < 30,
            "окно уехало к строке 30: {scroll}"
        );
    }

    /// `F` — дочитывать хвост: файл вырос, окно перечитало и встало в конец.
    #[test]
    fn follow_reads_the_tail_of_a_growing_file() {
        let mut lines = String::new();
        for number in 1..=40 {
            lines.push_str(&format!("строка {number}\n"));
        }
        let (mut shell, path) = shell_with_viewer("viewer-follow", lines.as_bytes());
        assert!(!shell.viewer_following());
        assert_eq!(shell.press("f"), Outcome::Done);
        assert!(shell.viewer_following());
        // Файл вырос: шаг дочитывания перечитывает и встаёт в конец.
        let mut grown = lines.clone();
        grown.push_str("хвост\n");
        std::fs::write(&path, grown.as_bytes()).expect("дописали");
        assert!(shell.viewer_follow_tick(), "хвост дочитан");
        let lines_now = shell
            .viewer()
            .map(|viewer| viewer.line_count())
            .unwrap_or(0);
        let scroll = shell.viewer().map(|viewer| viewer.scroll()).unwrap_or(0);
        assert!(
            scroll + 1 >= lines_now.saturating_sub(shell.viewer_rows_count()),
            "окно в конце файла"
        );
        // Файл не менялся — шаг ничего не делает.
        assert!(!shell.viewer_follow_tick());
        // Выключили — и хвост больше не догоняется.
        assert_eq!(shell.viewer_set_follow(false), Outcome::Done);
        assert!(!shell.viewer_following());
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
        assert!(
            !shell.watch_viewer_now(),
            "сразу после чтения изменений нет"
        );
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
        assert_eq!(
            shell.viewer().map(|viewer| viewer.scroll()),
            before,
            "место чтения не потеряно"
        );
        assert!(
            !shell.viewer_external_change(),
            "после перечитывания флага нет"
        );
    }

    #[test]
    fn ansi_colors_are_on_for_a_colored_log_and_off_after_the_toggle() {
        let (mut shell, _path) =
            shell_with_viewer("view-ansi", b"\x1b[31mERROR\x1b[0m ok\nplain\n");
        assert!(shell.viewer_has_ansi(), "в файле есть последовательности");
        assert!(
            shell.viewer_ansi_enabled(),
            "автоопределение включает цвета"
        );
        let colored = shell.viewer_rows().first().map(|row| row.text.clone());
        assert!(
            colored
                .as_deref()
                .is_some_and(|text| text.contains('\u{1b}')),
            "цвета отдаются как есть: {colored:?}"
        );
        assert!(matches!(shell.viewer_toggle_ansi(), Outcome::Done));
        assert!(!shell.viewer_ansi_enabled());
        let plain = shell.viewer_rows().first().map(|row| row.text.clone());
        assert_eq!(
            plain.as_deref(),
            Some("ERROR ok"),
            "последовательности вырезаны"
        );
        // Явная установка — та же дверь, что у протокола и кнопки окна.
        assert!(matches!(shell.viewer_set_ansi(true), Outcome::Done));
        assert!(shell.viewer_ansi_enabled());
        assert_eq!(shell.viewer_pointer_click(0, 1, 1), Outcome::Done);
        assert_eq!(
            shell.viewer_cursor(),
            Some((0, 1)),
            "ANSI-коды не занимают экранные колонки при позиционировании каретки"
        );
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
        assert_eq!(
            shell.viewer().map(|viewer| viewer.scroll()),
            Some(scrolled),
            "отказ не двигает окно"
        );
    }

    #[test]
    fn going_to_a_line_puts_that_line_in_the_window() {
        // Находка E: `scroll_to` сам вычитает единицу, а `viewer_goto_line`
        // вычитал её ещё раз — окно вставало на строку выше.
        let (mut shell, _path) = shell_with_viewer("view-goto-exact", &numbered(200));
        shell.set_viewer_rows(Some(5));
        assert!(matches!(shell.viewer_goto_line(50), Outcome::Done));
        let scroll = shell.viewer().expect("открыт").scroll();
        assert!(
            scroll <= 49 && scroll + 5 > 49,
            "строка 50 (с нуля — 49) видна: scroll={scroll}"
        );
        // И заголовок разметки встаёт туда же, куда `view goto` с тем же номером.
        let dir = work_dir("view-goto-heading");
        let path = dir.join("note.md");
        let mut text = String::new();
        for number in 1..=60 {
            if number % 20 == 0 {
                text.push_str(&format!("## Раздел {number}\n\n"));
            }
            text.push_str(&format!("строка {number}\n\n"));
        }
        std::fs::write(&path, text.as_bytes()).expect("файл");
        let mut markdown = Shell::new(&dir).expect("оболочка");
        assert_eq!(markdown.open_view_path(&path), Outcome::Done);
        markdown.set_viewer_rows(Some(5));
        assert!(matches!(
            markdown.viewer_goto_heading_index(1),
            Outcome::Done
        ));
        let by_heading = markdown.viewer().expect("открыт").scroll();
        let line = markdown
            .viewer()
            .expect("открыт")
            .headings()
            .get(1)
            .map(|heading| heading.line)
            .expect("второй заголовок");
        assert!(matches!(markdown.viewer_goto_line(line), Outcome::Done));
        assert_eq!(
            by_heading,
            markdown.viewer().expect("открыт").scroll(),
            "заголовок и `view goto` с его номером ставят окно одинаково"
        );
    }

    #[test]
    fn reloading_a_vanished_binary_file_is_an_error_not_an_empty_view() {
        let dir = work_dir("viewer-reload-gone");
        let path = dir.join("data.bin");
        std::fs::write(&path, vec![0u8; 100]).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&path), Outcome::Done);
        assert_eq!(shell.press("3"), Outcome::Done, "режим hex удержан");
        assert_eq!(shell.viewer_mode(), ViewerMode::Hex);

        std::fs::remove_file(&path).expect("убрать файл");
        let outcome = shell.viewer_reload();
        assert!(
            matches!(outcome, Outcome::Error(_)),
            "F5 по исчезнувшему файлу — отказ, а не пустой успех: {outcome:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_cache_does_not_serve_a_replaced_file_with_the_same_stamp() {
        let dir = work_dir("viewer-cache-replaced");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\ntwo\n").expect("файл");
        let stamp = tn_fs::file_stamp(&file).expect("метка");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        assert_eq!(shell.viewer_close(), Outcome::Done);

        // Замена целиком (другой элемент) с тем же размером и тем же временем:
        // ключ кэша совпадает, содержимое уже другое.
        let replacement = dir.join("replacement.tmp");
        std::fs::write(&replacement, b"ONE\nTWO\n").expect("замена");
        std::fs::remove_file(&file).expect("убрать оригинал");
        std::fs::rename(&replacement, &file).expect("поставить замену");
        if let Some(modified) = stamp.modified {
            let handle = std::fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .expect("открыть для времени");
            handle
                .set_times(std::fs::FileTimes::new().set_modified(modified))
                .expect("вернуть метку времени");
        }

        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        let rows = shell.viewer_rows();
        assert!(
            rows[0].text.contains("ONE"),
            "показано новое содержимое, а не кэш: {:?}",
            rows.iter().map(|row| row.text.clone()).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_and_cut_short_files_say_the_truth_about_their_lines() {
        // Находка D: у hex-дампа `lines` пустые, и статистика говорила «строк: 0»
        // при 125 строках; усечённый файл считался без пометки.
        let dir = work_dir("viewer-stats-hex");
        let binary = dir.join("data.bin");
        std::fs::write(&binary, vec![0u8; 2000]).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&binary), Outcome::Done);
        let viewer = shell.viewer().expect("открыт");
        assert!(viewer.line_count() > 1, "hex-дамп листается");
        assert_eq!(
            viewer.stats().lines,
            viewer.line_count(),
            "в статистике столько же строк, сколько в дампе"
        );
        assert!(!viewer.stats_label().contains("показано начало"));

        // Усечённый файл: в подписи видно, что цифры — про начало.
        let big = dir.join("big.txt");
        let text: String = (1..=4000).map(|n| format!("строка {n}\n")).collect();
        std::fs::write(&big, text.as_bytes()).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&big), Outcome::Done);
        let viewer = shell.viewer().expect("открыт");
        if viewer.truncated() {
            assert!(
                viewer.stats_label().contains("показано начало"),
                "{}",
                viewer.stats_label()
            );
        }
        // `Viewer::rows` не отдаёт лишнюю строку: их не больше, чем видно.
        let visible = shell.text_rows_count(tn_core::winmenu::WindowKind::Viewer);
        assert!(
            shell.viewer_rows().len() <= visible,
            "строк {} при видимых {visible}",
            shell.viewer_rows().len()
        );
    }

    #[test]
    fn hex_and_binary_screens_read_one_range_and_keep_offsets() {
        // Экран дампа читается одним диапазоном, а не строкой за открытием файла:
        // смещения и последняя неполная строка при этом те же, что у построчного чтения.
        let dir = work_dir("viewer-dump-range");
        let path = dir.join("dump.bin");
        let bytes: Vec<u8> = (0u8..200).collect();
        std::fs::write(&path, &bytes).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&path), Outcome::Done);
        shell.set_text_rows(tn_core::winmenu::WindowKind::Viewer, Some(20));

        assert_eq!(shell.viewer_set_mode("hex"), Outcome::Done);
        let rows = shell.viewer_rows();
        assert!(rows.len() > 1, "дамп не пуст: {}", rows.len());
        assert!(
            rows[0].text.starts_with("00000000"),
            "первая строка с начала файла: {}",
            rows[0].text
        );
        assert!(rows[0].text.contains("00 01 02"), "{}", rows[0].text);
        let last = rows.last().expect("последняя строка");
        assert!(
            last.text.starts_with("000000C0"),
            "последняя строка — смещение 192: {}",
            last.text
        );

        shell.set_text_rows(tn_core::winmenu::WindowKind::Viewer, Some(5));
        assert_eq!(shell.viewer_scroll(2), Outcome::Done);
        let rows = shell.viewer_rows();
        assert!(
            rows[0].text.starts_with("00000020"),
            "после прокрутки экран начинается со строки 2: {}",
            rows[0].text
        );

        assert_eq!(shell.viewer_scroll(-100), Outcome::Done);
        assert_eq!(shell.viewer_set_mode("binary"), Outcome::Done);
        let rows = shell.viewer_rows();
        assert_eq!(rows.len(), 4, "200 байт — три полные строки и хвост");
        assert_eq!(rows[0].text.chars().count(), 64);
        assert_eq!(rows[3].text.chars().count(), 8);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dump_selection_spans_the_range_including_the_last_partial_row() {
        // Выделение дампа читает диапазон блоками, а не строкой за открытием файла;
        // последняя неполная строка при этом не теряется и не дополняется.
        let dir = work_dir("viewer-dump-selection");
        let path = dir.join("dump.bin");
        std::fs::write(&path, (0u8..200).collect::<Vec<_>>()).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));

        assert_eq!(shell.viewer_set_mode("hex"), Outcome::Done);
        assert_eq!(shell.press("f6"), Outcome::Done);
        // `Shift+End` — конец строки, не документа: до последней строки
        // выделение тянем стрелками вниз (каретка упирается в последнюю).
        for _ in 0..20 {
            assert_eq!(shell.press("shift-down"), Outcome::Done);
        }
        assert_eq!(shell.press("shift-end"), Outcome::Done);
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        let text = shell.last_clipboard().expect("буфер после копии");
        assert!(text.contains("00000000"), "первая строка дампа: {text}");
        assert!(
            text.contains("000000C0"),
            "последняя неполная строка на месте: {text}"
        );

        assert_eq!(shell.viewer_set_mode("binary"), Outcome::Done);
        assert_eq!(shell.press("f6"), Outcome::Done);
        for _ in 0..20 {
            assert_eq!(shell.press("shift-down"), Outcome::Done);
        }
        assert_eq!(shell.press("shift-end"), Outcome::Done);
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        let text = shell.last_clipboard().expect("буфер после копии");
        let last = text.lines().last().expect("последняя строка");
        assert_eq!(last, "........", "хвост файла — восемь точек: {text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_text_window_keeps_its_own_height() {
        // Находка F: одно поле `viewer_rows` на два окна — окно правки меньшей
        // высоты урезало просмотр и наоборот.
        let dir = work_dir("viewer-two-heights");
        let text = dir.join("note.txt");
        std::fs::write(&text, b"one\ntwo\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_view_path(&text), Outcome::Done);
        shell.set_viewer_rows(Some(4));
        assert_eq!(shell.open_edit_path(&text), Outcome::Done);
        // Открытие правки высоту просмотра не трогает: слот у каждого свой.
        assert_eq!(shell.text_capacity(tn_core::winmenu::WindowKind::Viewer), 4);
        shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(9));
        assert_eq!(shell.text_capacity(tn_core::winmenu::WindowKind::Viewer), 4);
        assert_eq!(
            shell.text_capacity(tn_core::winmenu::WindowKind::Editor),
            9,
            "высоты не перебивают друг друга"
        );
    }

    #[test]
    fn a_second_look_at_the_same_file_comes_from_the_preview_cache() {
        // Кэш превью: ключ — путь, длина и время изменения. Второй `F3` на том же
        // файле берёт готовое, и это видно в `state`, а не только «на глаз».
        let dir = work_dir("viewer-cache-hit");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\ntwo\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");

        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        let first = shell.preview_stats();
        assert_eq!(
            (first.hits, first.misses, first.entries),
            (0, 1, 1),
            "первый показ — чтение"
        );
        assert_eq!(shell.viewer_close(), Outcome::Done);
        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        let second = shell.preview_stats();
        assert_eq!(
            (second.hits, second.misses, second.entries),
            (1, 1, 1),
            "второй показ — из кэша"
        );
        assert_eq!(
            shell.viewer().map(|viewer| viewer.line_count()),
            Some(2),
            "готовые строки те же"
        );
        // Сравниваем по полям, а не подстрокой: `state` собирает `serde_json`,
        // и порядок ключей в строке — не контракт (контракт — имена и значения).
        let state: serde_json::Value =
            serde_json::from_str(&shell.state_json()).expect("state — это JSON");
        assert_eq!(
            state["preview"]["hits"], 1,
            "протокол видит попадание: {state}"
        );
        assert_eq!(state["preview"]["misses"], 1, "и промах: {state}");
        assert_eq!(state["preview"]["entries"], 1, "и занятость: {state}");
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
        let classes: Vec<LineClass> = shell.viewer_rows().iter().map(|row| row.class).collect();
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
        let rows = shell.viewer().expect("просмотр открыт").rows(20, false, 80);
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
                .rows(5, false, 80)
                .iter()
                .all(|row| row.runs.is_empty()),
            "у обычного текста разметки нет"
        );
    }

    #[test]
    fn markdown_table_uses_the_viewer_width_not_a_fixed_default() {
        let dir = work_dir("viewer-md-width");
        let file = dir.join("width.md");
        std::fs::write(&file, "| Имя | Описание |\n| --- | --- |\n| значение | очень длинное описание для проверки ширины таблицы |\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        shell.set_viewer_rows(Some(30));
        let kind = tn_core::winmenu::WindowKind::Viewer;
        shell.set_text_cols(kind, Some(30));
        let narrow = shell.viewer_rows();
        shell.set_text_cols(kind, Some(100));
        let wide = shell.viewer_rows();
        assert!(narrow.len() > wide.len(), "в узком окне больше переносов");
        assert!(narrow.iter().all(|row| row.text.chars().count() <= 30));
        assert!(
            wide.iter()
                .any(|row| row.text.contains("очень длинное описание"))
        );
    }

    #[test]
    fn markdown_wrapped_fragments_map_mouse_selection_to_rendered_text() {
        let dir = work_dir("viewer-md-selection-wrap");
        let file = dir.join("selection.md");
        std::fs::write(&file, "abcdefghijklmno\n").expect("file");
        let mut shell = Shell::new(&dir).expect("shell");
        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        shell.set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(5));
        let map = shell.viewer_fragment_columns(0, 1);
        assert_eq!(map, vec![5, 6, 7, 8, 9, 10]);
        assert_eq!(shell.viewer_pointer_click(0, map[1], 1), Outcome::Done);
        assert_eq!(shell.viewer_pointer_drag(0, map[4]), Outcome::Done);
        assert_eq!(
            shell.viewer().and_then(|v| v.selected_text()).as_deref(),
            Some("ghi")
        );
        assert_eq!(shell.viewer_select_all(), Outcome::Done);
        assert_eq!(
            shell.viewer().and_then(|v| v.selected_text()).as_deref(),
            Some("abcdefghijklmno")
        );
    }

    #[test]
    fn table_fragment_maps_to_the_matching_cell_substring() {
        let dir = work_dir("viewer-md-selection-table");
        let file = dir.join("selection.md");
        std::fs::write(
            &file,
            "| A | B |\n| --- | --- |\n| x | alpha bravo charlie delta |\n",
        )
        .expect("file");
        let mut shell = Shell::new(&dir).expect("shell");
        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        shell.set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(16));
        let viewer = shell.viewer().expect("viewer");
        let lines = viewer.rows(30, true, 16);
        let target = lines
            .iter()
            .find(|line| line.text.contains("bravo"))
            .expect("fragment");
        let first = lines
            .iter()
            .position(|line| line.number.trim() == "3")
            .expect("source row");
        let index = lines
            .iter()
            .position(|line| std::ptr::eq(line, target))
            .expect("index");
        let fragment = index - first;
        let column = target
            .text
            .chars()
            .collect::<String>()
            .find("bravo")
            .expect("word");
        let column = target.text[..column].chars().count();
        let map = shell.viewer_fragment_columns(2, fragment);
        assert_eq!(shell.viewer_pointer_click(2, map[column], 1), Outcome::Done);
        assert_eq!(shell.viewer_pointer_drag(2, map[column + 5]), Outcome::Done);
        assert_eq!(
            shell.viewer().and_then(|v| v.selected_text()).as_deref(),
            Some("bravo")
        );
    }

    #[test]
    fn markdown_opens_wrapped_and_exposes_source_table_kinds() {
        let dir = work_dir("viewer-md-default-wrap");
        let file = dir.join("table.md");
        std::fs::write(&file, "Long paragraph that must be broken into several rows.\n\n| A | B |\n| --- | --- |\n| x | y |\n").expect("file");
        let mut shell = Shell::new(&dir).expect("shell");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        assert!(shell.wrap_enabled());
        shell.set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(15));
        let rows = shell.viewer_rows();
        assert!(rows.len() > 1 && rows[1].number.is_empty());
        assert!(matches!(
            shell.viewer_markdown_kind(2),
            Some(tn_core::markdown::MarkdownKind::TableRow { header: true, .. })
        ));
        assert!(matches!(
            shell.viewer_markdown_kind(3),
            Some(tn_core::markdown::MarkdownKind::TableRule { .. })
        ));
        assert!(matches!(shell.viewer_set_raw(true), Outcome::Done));
        assert!(shell.viewer_markdown_kind(2).is_none());
    }

    #[test]
    fn a_table_row_taller_than_the_viewport_can_be_scrolled_to_the_end_and_back() {
        let dir = work_dir("viewer-md-tall-row");
        let file = dir.join("table.md");
        let body = (0..30)
            .map(|i| format!("word{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        std::fs::write(
            &file,
            format!("| Name | Description |\n| --- | --- |\n| long | {body} |\n"),
        )
        .expect("file");
        let mut shell = Shell::new(&dir).expect("shell");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        shell.set_viewer_rows(Some(4));
        shell.set_text_cols(tn_core::winmenu::WindowKind::Viewer, Some(24));
        let (total, _) = shell.viewer_visual_metrics();
        assert!(total > 4);
        let mut seen = String::new();
        for _ in 0..total {
            let rows = shell.viewer_rows();
            for row in rows {
                seen.push_str(&row.text);
                seen.push(' ');
            }
            shell.viewer_scroll(1);
        }
        assert!(seen.contains("word00"), "first fragment: {seen}");
        assert!(seen.contains("word29"), "last fragment: {seen}");
        let (_, bottom) = shell.viewer_visual_metrics();
        assert_eq!(bottom, total.saturating_sub(4));
        assert_eq!(shell.viewer_scroll_fraction(0.0), Outcome::Done);
        assert_eq!(shell.viewer_visual_metrics().1, 0);
        assert_eq!(shell.viewer_scroll_fraction(1.0), Outcome::Done);
        assert_eq!(shell.viewer_visual_metrics().1, bottom);
        let rows = shell.viewer_rows();
        assert_eq!(
            rows[0].number.trim(),
            "3",
            "continuation maps to the source row"
        );
        assert_eq!(shell.viewer_set_raw(true), Outcome::Done);
        assert_eq!(shell.viewer_visual_metrics().0, 3);
    }

    #[test]
    fn changing_width_clamps_a_table_fragment_and_keeps_rows_visible() {
        let dir = work_dir("viewer-md-resize");
        let file = dir.join("table.md");
        std::fs::write(
            &file,
            format!("| A | B |\n| - | - |\n| x | {} |\n", "words ".repeat(90)),
        )
        .expect("file");
        let mut shell = Shell::new(&dir).expect("shell");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        shell.set_viewer_rows(Some(4));
        let kind = tn_core::winmenu::WindowKind::Viewer;
        shell.set_text_cols(kind, Some(20));
        shell.viewer_scroll_fraction(1.0);
        shell.set_text_cols(kind, Some(200));
        assert!(!shell.viewer_rows().is_empty());
        assert!(shell.viewer_visual_metrics().1 < shell.viewer_visual_metrics().0);
    }

    /// Разметка тоже выделяется: при каретке окно показывает её строками модели,
    /// и `Ctrl+C` копирует текст без маркеров — то, что видно.
    #[test]
    fn the_cursor_selects_rendered_markdown_lines() {
        let dir = work_dir("viewer-md-cursor");
        let file = dir.join("README.md");
        std::fs::write(&file, b"# Title\n\nplain **text**\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));
        assert_eq!(shell.press("f6"), Outcome::Done);
        assert_eq!(shell.press("shift-down"), Outcome::Done);
        let selection = shell
            .text_selection(tn_core::winmenu::WindowKind::Viewer)
            .expect("выделение в разметке");
        assert_eq!(selection.start, (0, 0));
        assert_eq!(selection.end, (1, 0));
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("Title\n"));
        let _ = std::fs::remove_dir_all(&dir);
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
        assert!(
            !shell.viewer_raw_enabled(),
            "по умолчанию — красивый рендер"
        );
        assert_eq!(
            shell.viewer().expect("просмотр открыт").rows(20, false, 80)[0].text,
            "Title",
            "маркер заголовка скрыт"
        );

        assert_eq!(shell.viewer_toggle_raw(), Outcome::Done);
        assert!(shell.viewer_raw_enabled(), "исходник включён");
        let raw = shell.viewer().expect("просмотр открыт").rows(20, false, 80);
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
        assert!(
            shell.viewer_raw_enabled(),
            "перечитывание сохраняет исходник"
        );
        assert_eq!(shell.viewer_toggle_raw(), Outcome::Done);
        assert!(!shell.viewer_raw_enabled());
    }

    #[test]
    fn a_search_for_spaces_is_not_treated_as_an_empty_query() {
        let (mut shell, _) = shell_with_viewer("viewer-space-search", b"left right\n");
        assert_eq!(shell.viewer_search(" "), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").matches(), 1);
    }

    #[test]
    fn wrapped_markdown_rows_keep_their_styles() {
        // Перенос режет строку на части: куски разметки обязаны доехать до своей части
        // (`slice_runs`), иначе в режиме переноса разметка ехала в окно голым текстом.
        let dir = work_dir("viewer-wrap-runs");
        let path = dir.join("note.md");
        std::fs::write(
            &path,
            "# Заголовок\n\n| A | B |\n| --- | --- |\n| **жир** | текст |\n",
        )
        .expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert_eq!(shell.open_view_path(&path), Outcome::Done);
        let viewer = shell.viewer().expect("просмотр");
        let rows = viewer.rows(20, true, 10);
        assert!(rows.len() > 5, "перенос нарезал строки: {}", rows.len());
        assert!(
            rows.iter()
                .filter(|row| !row.text.is_empty())
                .all(|row| !row.runs.is_empty()),
            "у каждой непустой части переноса есть стили: {:?}",
            rows.iter().map(|row| row.text.clone()).collect::<Vec<_>>()
        );
        let joined: String = rows.iter().map(|row| row.text.as_str()).collect();
        assert!(
            joined.contains("Заголовок"),
            "заголовок цел после переноса: {joined}"
        );
        // Таблица при ширине окна 10 знаков перерисовывается под него: части
        // строки таблицы — с границами на месте, а не куски готовой строки.
        assert!(
            rows.iter()
                .any(|row| row.text.starts_with('│') && row.text.ends_with('│')),
            "таблица подогнана под окно: {joined}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_search_looks_at_what_the_window_shows_not_at_the_source() {
        // `F3-23`: в разметке `##` и `**` на экране не видны — находить их значит водить
        // человека по строкам, которых он не видит. В исходнике — наоборот, ищем по файлу.
        let dir = work_dir("viewer-md-search-shown");
        let file = dir.join("README.md");
        std::fs::write(&file, b"# Title\n\nplain **text** and `code`\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        assert!(matches!(shell.open_view_path(&file), Outcome::Done));

        assert_eq!(shell.viewer().expect("просмотр").search_in(), "shown");
        assert!(
            shell.state_json().contains("\"search_in\":\"shown\""),
            "{}",
            shell.state_json()
        );
        // Маркер скрыт в окне — его не должно быть и в найденном.
        assert_eq!(
            shell.viewer_search("**text**"),
            Outcome::Error("no-match".to_string()),
            "ищем показанное, а не исходник"
        );
        // Слово из показанной строки находится; номер — номер исходной строки, с единицы.
        assert_eq!(shell.viewer_search("text"), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").hit(), Some(3));
        assert_eq!(shell.viewer_search("Title"), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").hit(), Some(1));

        // «Исходник» (`Ctrl+Shift+M`) возвращает поиск по файлу — и это видно в `state`.
        assert_eq!(shell.viewer_toggle_raw(), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").search_in(), "source");
        assert!(
            shell.state_json().contains("\"search_in\":\"source\""),
            "{}",
            shell.state_json()
        );
        assert_eq!(shell.viewer_search("**text**"), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").hit(), Some(3));
        let _ = std::fs::remove_dir_all(&dir);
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
            shell.text_rows[tn_core::winmenu::WindowKind::Viewer.index()].is_none(),
            "вместе с просмотром сбрасывается и высота окна"
        );
        assert!(
            shell.text_rows[tn_core::winmenu::WindowKind::Editor.index()].is_none(),
            "высота правки от просмотра не зависит"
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

        assert_eq!(
            shell.viewer_search("beta"),
            Outcome::Done,
            "регистр не важен"
        );
        assert_eq!(shell.viewer().expect("открыт").hit(), Some(2));
        assert_eq!(
            shell.viewer_search("delta"),
            Outcome::Error("no-match".to_string())
        );
        assert_eq!(
            shell.viewer().expect("открыт").hit(),
            None,
            "промах не оставляет следа"
        );
    }

    /// «Сколько» у просмотра значит то же, что у правки и у замены: вхождения, а не строки
    /// (`F4-13`). Два `foo` в одной строке — два совпадения, и `n` останавливается на каждом.
    #[test]
    fn the_viewer_counts_occurrences_not_lines() {
        let dir = work_dir("viewer-search-occurrences");
        let file = dir.join("log.txt");
        std::fs::write(&file, b"foo foo\nbar\nfoo\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_view_path(&file), Outcome::Done);

        assert_eq!(shell.viewer_search("foo"), Outcome::Done);
        let viewer = shell.viewer().expect("просмотр");
        assert_eq!(viewer.matches(), 3, "три вхождения, а не две строки");
        assert_eq!(viewer.current_match(), Some(1));
        assert_eq!(viewer.hit(), Some(1));
        assert_eq!(
            viewer.hit_position(),
            Some((0, 0)),
            "вхождение знает и колонку"
        );

        assert_eq!(shell.viewer_next_match(1), Outcome::Done);
        let viewer = shell.viewer().expect("просмотр");
        assert_eq!(viewer.current_match(), Some(2));
        assert_eq!(viewer.hit(), Some(1), "второе вхождение — в той же строке");
        assert_eq!(viewer.hit_position(), Some((0, 4)));

        assert_eq!(shell.viewer_next_match(1), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").hit(), Some(3));
        assert_eq!(shell.viewer_next_match(1), Outcome::Done);
        assert_eq!(
            shell.viewer().expect("просмотр").current_match(),
            Some(1),
            "с последнего — по кругу к первому"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `F3-22`: `F8` в просмотре не видел первую строку окна — старт был `scroll + delta`.
    /// Теперь первый `F8` берёт верхнюю видимую строку включительно, повтор идёт за находкой,
    /// `Shift+F8` — перед ней, а перечитывание файла снимает якорь.
    #[test]
    fn f8_finds_a_problem_in_the_first_visible_line() {
        let (mut shell, _path) = shell_with_viewer(
            "viewer-f8-first",
            b"ERROR: first\nplain two\nERROR: third\nplain four\n",
        );
        assert_eq!(
            shell.viewer_next_problem(1),
            Outcome::Done,
            "ошибка в первой строке файла находится"
        );
        assert_eq!(shell.viewer().expect("просмотр").problem_line(), Some(1));
        assert_eq!(shell.viewer_next_problem(1), Outcome::Done);
        assert_eq!(
            shell.viewer().expect("просмотр").problem_line(),
            Some(3),
            "повторный F8 идёт за найденной строкой"
        );
        assert_eq!(
            shell.viewer_next_problem(1),
            Outcome::Error("no-problem".to_string()),
            "дальше ошибок нет — честный отказ"
        );
        assert_eq!(shell.viewer_next_problem(-1), Outcome::Done);
        assert_eq!(
            shell.viewer().expect("просмотр").problem_line(),
            Some(1),
            "Shift+F8 идёт перед найденной строкой"
        );
        // Перечитывание — новый `Viewer`: якорь снят, первый `F8` снова берёт верх окна.
        assert_eq!(shell.viewer_reload(), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").problem_line(), None);
        assert_eq!(shell.viewer_next_problem(1), Outcome::Done);
        assert_eq!(shell.viewer().expect("просмотр").problem_line(), Some(1));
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
        assert_eq!(
            viewer.line_count(),
            6,
            "строки карточки, а не hex по размеру"
        );
        let rows = shell.viewer_rows();
        assert_eq!(rows.len(), 6, "{rows:?}");
        assert!(rows[0].text.contains("PNG"), "{}", rows[0].text);
        assert!(
            rows.iter().any(|row| row.text.contains("окно рисует файл")),
            "{rows:?}"
        );
        let screen = shell.render_viewer();
        // Футер печатается из общего снимка (`F4-19`): хвост про картинку есть, а
        // порядок частей задаёт снимок, а не окно.
        assert!(screen.contains("картинка: показана в окне"), "{screen}");
        let state = shell.state_json();
        assert!(state.contains("\"image\":\"PNG 40×20\""), "{state}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Оглавление, статистика и справки

    fn shell_with_note(name: &str) -> (Shell, PathBuf) {
        let dir = work_dir(name);
        let path = dir.join("note.md");
        std::fs::write(
            &path,
            "# Начало\n\nТекст с двумя словами.\n\n## Второй раздел\n\nЕщё строка.\n\n### Третий\n\nконец\n",
        )
        .expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        (shell, dir)
    }

    #[test]
    fn the_document_statistics_are_counted_once_and_visible() {
        let (shell, dir) = shell_with_note("stats");
        let stats = shell.viewer_stats().expect("статистика");
        assert_eq!(stats.lines, 11);
        assert_eq!(stats.words, 14);
        assert!(stats.chars > 40, "{stats:?}");
        // Подпись — одна на окно, меню и протокол.
        assert_eq!(shell.viewer_stats_text(), stats.label());
        let screen = shell.render_viewer();
        assert!(screen.contains(&stats.short()), "{screen}");
        let state = shell.state_json();
        assert!(state.contains("\"words\":14"), "{state}");
        assert!(state.contains("\"headings\":3"), "{state}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_outline_lists_headings_and_ctrl_j_jumps_to_one() {
        let (mut shell, dir) = shell_with_note("outline");
        let outline = shell.viewer_outline_text();
        assert!(outline.starts_with("1. Начало — строка 1"), "{outline}");
        assert!(
            outline.contains("2.   Второй раздел — строка 5"),
            "{outline}"
        );
        assert!(outline.contains("3.     Третий — строка 9"), "{outline}");

        // Окно теста низкое: иначе весь файл влезает и «переход» ничего не двигает.
        shell.set_viewer_rows(Some(3));
        // `Ctrl+J` открывает список так же, как `Ctrl+G` — поле перехода.
        assert_eq!(shell.press("ctrl-j"), Outcome::Done);
        let dialog = shell.dialog().expect("оглавление");
        assert_eq!(dialog.kind, tn_core::dialog::DialogKind::Outline);
        assert_eq!(dialog.pick_items().len(), 3);
        // Стрелка вниз — второй заголовок, `Enter` ведёт окно к нему.
        assert_eq!(shell.press("down"), Outcome::Done);
        assert_eq!(shell.press("enter"), Outcome::Done);
        assert!(shell.dialog().is_none());
        let scroll = shell.viewer().expect("просмотр").scroll();
        assert!(scroll >= 2, "окно не поехало к заголовку: {scroll}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_outline_door_takes_a_number_or_a_part_of_the_title() {
        let (mut shell, dir) = shell_with_note("outline-door");
        shell.set_viewer_rows(Some(3));
        assert!(matches!(shell.viewer_goto_heading("3"), Outcome::Done));
        assert!(shell.viewer().expect("просмотр").scroll() >= 6);
        assert!(matches!(shell.viewer_goto_heading("второй"), Outcome::Done));
        assert_eq!(
            shell.viewer_goto_heading("9"),
            Outcome::Error("heading-out-of-range: 9 (1..=3)".to_string())
        );
        assert_eq!(
            shell.viewer_goto_heading("нет такого"),
            Outcome::Error("heading-not-found: нет такого".to_string())
        );
        assert_eq!(
            shell.viewer_goto_heading("  "),
            Outcome::Error("bad-heading: empty".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_text_file_says_it_has_no_outline() {
        let dir = work_dir("no-outline");
        let path = dir.join("plain.txt");
        std::fs::write(&path, "просто текст\nещё строка\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        assert_eq!(shell.viewer_outline_text(), "none\n");
        assert_eq!(
            shell.press("ctrl-j"),
            Outcome::Error("no-headings".to_string())
        );
        assert_eq!(
            shell.viewer_goto_heading("любой"),
            Outcome::Error("no-headings".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f1_opens_the_cheatsheet_and_escape_returns_to_the_file() {
        let (mut shell, dir) = shell_with_note("sheet");
        let path = shell.viewer().expect("просмотр").path().to_path_buf();
        assert_eq!(shell.press("f1"), Outcome::Done);
        let viewer = shell.viewer().expect("шпаргалка");
        assert_eq!(viewer.builtin(), Some(tn_core::help::Sheet::Markdown));
        let screen = shell.render_viewer();
        assert!(screen.contains("Шпаргалка по Markdown"), "{screen}");
        assert!(screen.contains("слов:"), "{screen}");
        assert!(screen.contains("Esc — назад"), "{screen}");

        // В шпаргалке работает всё, что в файле: поиск и оглавление.
        assert!(matches!(shell.viewer_search("таблица"), Outcome::Done));
        assert!(shell.viewer_outline().len() >= 4);

        // `Esc` возвращает файл, а не закрывает окно.
        assert_eq!(shell.press("escape"), Outcome::Done);
        let back = shell.viewer().expect("файл вернулся");
        assert_eq!(back.builtin(), None);
        assert_eq!(back.path(), path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sheet_is_not_a_file_and_says_so() {
        let (mut shell, dir) = shell_with_note("sheet-refuse");
        assert_eq!(shell.press("f1"), Outcome::Done);
        assert_eq!(
            shell.viewer_step_file(1),
            Outcome::Error("help-not-a-file".to_string())
        );
        assert_eq!(
            shell.viewer_toggle_follow(),
            Outcome::Error("help-not-a-file".to_string())
        );
        // Диска у справки нет: слежение молчит, а не кричит «изменён снаружи».
        assert!(!shell.watch_viewer_now());
        assert!(!shell.viewer_external_change());
        // `F5` собирает её заново, а не читает пустой путь.
        assert_eq!(shell.viewer_reload(), Outcome::Done);
        assert_eq!(
            shell.viewer().expect("шпаргалка").builtin(),
            Some(tn_core::help::Sheet::Markdown)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_keys_sheet_is_built_from_the_menus_and_keeps_the_crosses() {
        let (mut shell, dir) = shell_with_note("keys-sheet");
        assert_eq!(shell.window_action("help keys"), Outcome::Done);
        assert_eq!(
            shell.viewer().expect("шпаргалка").builtin(),
            Some(tn_core::help::Sheet::Keys)
        );
        // Окно теста высокое: шпаргалка длиннее любого экрана, а проверяем мы
        // не прокрутку, а содержимое.
        shell.set_viewer_rows(Some(400));
        let screen = shell.render_viewer();
        assert!(screen.contains("Клавиши окон"), "{screen}");
        assert!(screen.contains("Окно правки"), "{screen}");
        assert!(screen.contains("Окно просмотра"), "{screen}");
        // Клавиши — те же подписи, что в меню, вместе с `✗` у планов.
        assert!(
            screen.contains("Ctrl+J") || screen.contains("Ctrl+Home"),
            "{screen}"
        );
        assert!(screen.contains("✗"), "{screen}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_help_points_of_the_menu_open_the_sheets() {
        use tn_core::winmenu::WindowKind;
        let (mut shell, dir) = shell_with_note("menu-help");
        // «Справка» — последний раздел меню просмотра: шпаргалка и клавиши.
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "help", 0),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer().expect("шпаргалка").builtin(),
            Some(tn_core::help::Sheet::Markdown)
        );
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "help", 1),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer().expect("шпаргалка").builtin(),
            Some(tn_core::help::Sheet::Keys)
        );
        // Пункт планов меню не нажимается — он с `✗`.
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "features", 0),
            Outcome::Error("menu-missing: Сплит: исходник и разметка".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Кодировка просмотра по выбору: байты `E9 E8` читаются выбранной страницей, а не той, что
    /// назвал автоопределитель; выбор держится для соседнего файла и снимается словом `auto`.
    #[test]
    fn a_chosen_encoding_redecodes_the_open_file_and_sticks_until_auto() {
        let dir = work_dir("viewer-encoding");
        std::fs::write(dir.join("a.txt"), [0xE9, 0xE8, b'\n']).expect("файл");
        std::fs::write(dir.join("b.txt"), [0xE9, 0xE8, b'\n']).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        let auto_text = shell.render_viewer();
        assert_eq!(shell.viewer_chosen_encoding(), None, "до выбора — авто");

        assert_eq!(shell.viewer_set_encoding("Windows-1251"), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.encoding()),
            Some(tn_fs::TextEncoding::Windows1251)
        );
        let shown = shell.render_viewer();
        assert!(shown.contains("йи"), "декодировано 1251: {shown}");
        assert_eq!(
            shell.viewer_chosen_encoding(),
            Some(tn_fs::TextEncoding::Windows1251)
        );

        // Соседний файл читается той же страницей — как кодовая страница в Lister.
        assert_eq!(shell.viewer_step_file(1), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.encoding()),
            Some(tn_fs::TextEncoding::Windows1251)
        );
        // Имя без дефисов и регистра понимается; `auto` возвращает определитель.
        assert_eq!(shell.viewer_set_encoding("windows1252"), Outcome::Done);
        let shown = shell.render_viewer();
        assert!(shown.contains("éè"), "декодировано 1252: {shown}");
        assert_eq!(shell.viewer_set_encoding("auto"), Outcome::Done);
        assert_eq!(shell.viewer_chosen_encoding(), None);
        // Кэш не подсовывает выбранную кодировку под авто: текст снова такой, как при первом показе.
        assert_eq!(
            shell.viewer_step_file(-1),
            Outcome::Done,
            "обратно к первому файлу"
        );
        assert_eq!(shell.render_viewer(), auto_text);

        assert_eq!(
            shell.viewer_set_encoding("nonsense"),
            Outcome::Error("unknown-encoding: nonsense".to_string())
        );
        // У справки кодировки нет — отказ, как у follow.
        assert_eq!(
            shell.open_sheet(tn_core::help::Sheet::Markdown),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer_set_encoding("KOI8-R"),
            Outcome::Error("help-not-a-file".to_string())
        );
        assert_eq!(
            shell.viewer_chosen_encoding(),
            None,
            "отказ ничего не меняет"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Меню «Кодировка»: пункт страницы выбирает её, `●` стоит ровно на одном пункте, и у каждого
    /// декодера `tn-fs` есть свой пункт — новый декодер без пункта тест заметит.
    #[test]
    fn the_encoding_menu_covers_every_decoder_and_marks_the_chosen_one() {
        use tn_core::winmenu::{WindowEntry, WindowKind};
        for encoding in tn_fs::TextEncoding::ALL {
            if encoding == tn_fs::TextEncoding::Utf8Bom {
                continue;
            }
            let id = format!("encoding {}", encoding.label());
            assert!(
                tn_core::winmenu::menus(WindowKind::Viewer)
                    .iter()
                    .any(|menu| menu.entries.iter().any(|entry| matches!(
                        entry,
                        WindowEntry::Radio { id: found, .. } if *found == id
                    ))),
                "у {} нет пункта меню",
                encoding.label()
            );
        }
        let dir = work_dir("viewer-encoding-menu");
        std::fs::write(dir.join("a.txt"), [0xE9, 0xE8, b'\n']).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        let index = |label: &str| {
            tn_core::winmenu::menus(WindowKind::Viewer)
                .iter()
                .find(|menu| menu.id == "encoding")
                .and_then(|menu| {
                    menu.entries.iter().position(|entry| {
                        matches!(
                            entry,
                            WindowEntry::Radio { label: text, .. } if *text == label
                        )
                    })
                })
                .unwrap_or_else(|| panic!("в «Кодировке» нет пункта «{label}»"))
        };
        let marks = |shell: &Shell| {
            let menu = shell
                .window_menus(WindowKind::Viewer)
                .into_iter()
                .find(|menu| menu.id == "encoding")
                .expect("раздел «Кодировка»");
            let marked: Vec<String> = menu
                .items
                .iter()
                .filter(|item| item.label.starts_with(crate::windowmenu::RADIO_ON))
                .map(|item| item.label.clone())
                .collect();
            marked
        };
        // Пока выбора не было — `●` у авто, и только один.
        assert_eq!(
            marks(&shell),
            vec![format!(
                "{}Настроенная для текущего шрифта",
                crate::windowmenu::RADIO_ON
            )]
        );
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "encoding", index("Кириллица Windows")),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer().map(|viewer| viewer.encoding()),
            Some(tn_fs::TextEncoding::Windows1251)
        );
        assert_eq!(
            marks(&shell),
            vec![format!("{}Кириллица Windows", crate::windowmenu::RADIO_ON)]
        );
        // `✗`-страница не нажимается, кодировка на месте.
        let greek = tn_core::winmenu::menus(WindowKind::Viewer)
            .iter()
            .find(|menu| menu.id == "encoding")
            .and_then(|menu| {
                menu.entries.iter().position(|entry| {
                    matches!(
                        entry,
                        WindowEntry::Missing { label, .. } if *label == "Греческая"
                    )
                })
            })
            .expect("✗ Греческая");
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "encoding", greek),
            Outcome::Error("menu-missing: Греческая".to_string())
        );
        assert_eq!(
            shell.viewer().map(|viewer| viewer.encoding()),
            Some(tn_fs::TextEncoding::Windows1251)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Режимы «Вид → 1…5»: hex и «двоичный» — для любого файла, «Только текст» читает двоичный,
    /// HTML снимает теги, «Графика» на не-картинке отказывает; `F5` режим держит, новый файл — авто.
    #[test]
    fn viewer_modes_follow_the_lister_digits_and_reset_for_a_new_file() {
        use tn_core::winmenu::{WindowEntry, WindowKind};
        let dir = work_dir("viewer-modes");
        std::fs::write(dir.join("a-note.txt"), "plain text line\n").expect("файл");
        std::fs::write(dir.join("b-bin.dat"), b"\x89PNG\r\n\x1a\n\x00\x01\x02").expect("файл");
        std::fs::write(
            dir.join("c-page.html"),
            "<html><body><h1>Привет &amp; мир</h1><p>Первый<br>второй</p></body></html>\n",
        )
        .expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.viewer_mode(), ViewerMode::Auto, "без окна — авто");
        assert!(matches!(
            shell.open_view_path(&dir.join("a-note.txt")),
            Outcome::Done
        ));
        assert_eq!(shell.viewer_mode(), ViewerMode::Auto);

        // `3` — hex-дамп текстового файла: смещение и байты, как у двоичного.
        assert_eq!(shell.press("3"), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Hex);
        let shown = shell.render_viewer();
        assert!(
            shown.contains("00000000  70 6C 61 69 6E"),
            "hex текстового: {shown}"
        );
        // `2` — строки по 64 знака без смещений; перевод строки показан пробелом.
        assert_eq!(shell.press("2"), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Binary);
        let shown = shell.render_viewer();
        assert!(
            shown.contains("plain text line ") && !shown.contains("00000000"),
            "двоичный вид: {shown}"
        );
        assert_eq!(
            shell.viewer_goto("0x8"),
            Outcome::Done,
            "смещение в пределах файла"
        );
        // `4` на тексте — отказ, режим на месте; неизвестное имя — отказ.
        assert_eq!(
            shell.press("4"),
            Outcome::Error(format!(
                "not-an-image: {}",
                dir.join("a-note.txt").display()
            ))
        );
        assert_eq!(shell.viewer_mode(), ViewerMode::Binary);
        assert_eq!(
            shell.viewer_set_mode("nonsense"),
            Outcome::Error("unknown-mode: nonsense".to_string())
        );
        // `F5` держит режим; меню «Вид» жмёт ту же дверь и ставит `●`.
        assert_eq!(shell.viewer_reload(), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Binary);
        let hex_index = tn_core::winmenu::menus(WindowKind::Viewer)
            .iter()
            .find(|menu| menu.id == "view")
            .and_then(|menu| {
                menu.entries.iter().position(|entry| {
                    matches!(
                        entry,
                        WindowEntry::Radio { label, .. } if *label == "Шестнадцатеричный"
                    )
                })
            })
            .expect("пункт «Шестнадцатеричный»");
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "view", hex_index),
            Outcome::Done
        );
        assert_eq!(shell.viewer_mode(), ViewerMode::Hex);
        let marked = |shell: &Shell, section: &str| -> Vec<String> {
            shell
                .window_menus(WindowKind::Viewer)
                .into_iter()
                .find(|menu| menu.id == section)
                .expect("раздел")
                .items
                .iter()
                .filter(|item| item.label.starts_with(crate::windowmenu::RADIO_ON))
                .map(|item| item.label.clone())
                .collect()
        };
        assert_eq!(
            marked(&shell, "view"),
            vec![format!("{}Шестнадцатеричный", crate::windowmenu::RADIO_ON)]
        );
        assert!(marked(&shell, "own").is_empty(), "авто не выбрано");

        // Соседний файл открывается в авто: у двоичного это hex, `1` читает его как текст.
        assert_eq!(shell.viewer_step_file(1), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("b-bin.dat"))
        );
        assert_eq!(shell.viewer_mode(), ViewerMode::Auto);
        assert!(shell.viewer().is_some_and(|viewer| viewer.binary()));
        assert_eq!(shell.press("1"), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Text);
        assert!(!shell.viewer().is_some_and(|viewer| viewer.binary()));
        let shown = shell.render_viewer();
        assert!(shown.contains("PNG"), "текст двоичного: {shown}");

        // `5` — HTML без тегов и мнемоник.
        assert_eq!(shell.viewer_step_file(1), Outcome::Done);
        assert_eq!(shell.press("5"), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Html);
        let shown = shell.render_viewer();
        assert!(
            shown.contains("Привет & мир"),
            "мнемоника развёрнута: {shown}"
        );
        assert!(
            !shown.contains("<h1>") && !shown.contains("<br>"),
            "теги сняты: {shown}"
        );
        assert!(shown.contains("второй"), "строка после <br>: {shown}");
        assert_eq!(shell.viewer().map(|viewer| viewer.line_count()), Some(3));
        // Авто снова: теги на месте, `●` в «Нашем» на «Режим: авто».
        assert_eq!(shell.viewer_set_mode("auto"), Outcome::Done);
        assert_eq!(shell.viewer_mode(), ViewerMode::Auto);
        assert!(shell.render_viewer().contains("<h1>"));
        assert_eq!(
            marked(&shell, "own"),
            vec![format!("{}Режим: авто", crate::windowmenu::RADIO_ON)]
        );
        // У справки режима нет — как у кодировки и follow.
        assert_eq!(
            shell.open_sheet(tn_core::help::Sheet::Markdown),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer_set_mode("hex"),
            Outcome::Error("help-not-a-file".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `Ctrl+E` — кодировка по кругу до авто; `Ctrl+C` — текст в буфер; `F2` — список
    /// просмотренных; «Сохранить как…» — диалог пути, запись без затирания.
    #[test]
    fn viewer_keys_copy_switch_files_and_save_as() {
        let dir = work_dir("viewer-keys");
        std::fs::write(dir.join("a.txt"), "one\n").expect("файл");
        std::fs::write(dir.join("b.html"), "<p>two</p>\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        assert_eq!(shell.viewer_chosen_encoding(), None);
        assert_eq!(shell.press("ctrl-e"), Outcome::Done);
        assert_eq!(
            shell.viewer_chosen_encoding(),
            Some(tn_fs::TextEncoding::ALL[0]),
            "первое нажатие — первая страница"
        );
        for _ in 0..tn_fs::TextEncoding::ALL.len() {
            assert_eq!(shell.press("ctrl-e"), Outcome::Done);
        }
        assert_eq!(
            shell.viewer_chosen_encoding(),
            None,
            "по кругу — снова авто"
        );

        // Копия как текст: файл как он есть, с переводом строки в конце.
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("one\n"));
        // `F2` — список просмотренных: текущий помечен, второй — на месте.
        assert!(matches!(
            shell.open_view_path(&dir.join("b.html")),
            Outcome::Done
        ));
        assert_eq!(
            shell.press("f2"),
            Outcome::Question("Переключить файл".to_string())
        );
        let items = shell
            .dialog()
            .map(|dialog| dialog.pick_items().to_vec())
            .unwrap_or_default();
        assert_eq!(items.len(), 2, "в истории два файла: {items:?}");
        assert!(items[0].starts_with("● ") && items[0].ends_with("b.html"));
        assert_eq!(shell.dialog_pick_to(1), Outcome::Done);
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert!(shell.dialog().is_none());
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("a.txt"))
        );

        // «Сохранить как…»: HTML без тегов пишется текстом, существующее не затирается.
        assert!(matches!(
            shell.open_view_path(&dir.join("b.html")),
            Outcome::Done
        ));
        assert_eq!(shell.viewer_set_mode("html"), Outcome::Done);
        assert_eq!(
            shell.open_save_view_as(),
            Outcome::Question("Сохранить как".to_string())
        );
        let (text, selection) = shell
            .dialog()
            .map(|dialog| (dialog.text.clone(), dialog.selection()))
            .expect("диалог пути");
        assert!(text.ends_with("b.html"));
        assert_eq!(
            selection,
            Some((text.len() - "b.html".len(), text.len())),
            "выделено имя"
        );
        assert_eq!(shell.dialog_cancel(), Outcome::Done);
        let target = dir.join("saved.txt");
        assert_eq!(shell.viewer_save_as(&target), Outcome::Done);
        assert_eq!(std::fs::read_to_string(&target).expect("записано"), "two\n");
        assert!(matches!(
            shell.viewer_save_as(&target),
            Outcome::Error(code) if code.starts_with("already-exists")
        ));
        assert_eq!(
            std::fs::read_to_string(&target).expect("не затёрто"),
            "two\n"
        );
        assert_eq!(
            shell.viewer_save_as(Path::new("")),
            Outcome::Error("bad-path: empty".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Выделение просмотра живёт в модели: `F6` включает каретку, `Shift` тянет
    /// выделение, `Ctrl+C` кладёт в системный буфер именно его, `Ctrl+A` — весь текст.
    #[test]
    fn the_viewer_cursor_selects_text_and_copies_it_through_the_model() {
        use tn_core::winmenu::WindowKind;
        let dir = work_dir("viewer-selection");
        std::fs::write(dir.join("a.txt"), "one two\nthree\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        assert_eq!(shell.viewer_cursor(), None, "без F6 каретки нет");

        assert_eq!(shell.press("f6"), Outcome::Done);
        assert_eq!(shell.viewer_cursor(), Some((0, 0)));
        assert_eq!(shell.press("shift-down"), Outcome::Done);
        let selection = shell
            .text_selection(WindowKind::Viewer)
            .expect("выделение есть");
        assert_eq!(selection.start, (0, 0));
        assert_eq!(selection.end, (1, 0));
        assert_eq!(selection.chars, 8);
        assert_eq!(selection.lines, 2);
        assert_eq!(selection.words, 2);

        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("one two\n"));

        // `Esc` — выход сразу: выделение и каретка умирают вместе с окном
        // (человек: первый `Esc` прыгал окном в начало файла, выход — со второго).
        assert_eq!(shell.press("escape"), Outcome::Done);
        assert!(shell.viewer().is_none(), "окно закрыто первым Esc");
        assert_eq!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done,
            "переоткрыли для дверей каретки ниже"
        );

        // Окно `F3` открывается с кареткой через эту дверь (`apply_windows`), и это не
        // нажатие `F6` за человека: повторный вызов ничего не гасит.
        assert_eq!(shell.viewer_set_cursor(true), Outcome::Done);
        assert_eq!(
            shell.viewer_cursor(),
            Some((0, 0)),
            "дверь включает каретку"
        );
        assert_eq!(shell.viewer_set_cursor(true), Outcome::Done);
        assert_eq!(
            shell.viewer_cursor(),
            Some((0, 0)),
            "повторная просьба — не выключение"
        );

        // `Ctrl+A` — весь текст, числа те же, что у правки.
        assert_eq!(shell.press("ctrl-a"), Outcome::Done);
        let all = shell
            .text_selection(WindowKind::Viewer)
            .expect("выделен весь текст");
        assert_eq!(all.start, (0, 0));
        assert_eq!(all.end, (1, 5));
        assert_eq!(all.chars, 13);
        assert_eq!(all.lines, 2);
        assert_eq!(all.words, 3);
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("one two\nthree"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Каретка работает и в дампе: hex и «двоичный» — такие же строки окна,
    /// и `Ctrl+C` копирует выделенный кусок дампа, а не весь файл.
    #[test]
    fn the_viewer_cursor_selects_hex_and_binary_rows_too() {
        use tn_core::winmenu::WindowKind;
        let dir = work_dir("viewer-dump-cursor");
        let path = dir.join("dump.bin");
        std::fs::write(&path, (0u8..=63).collect::<Vec<_>>()).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert!(matches!(shell.open_view_path(&path), Outcome::Done));
        assert_eq!(shell.viewer_set_mode("hex"), Outcome::Done);
        assert_eq!(shell.press("f6"), Outcome::Done);
        assert_eq!(shell.press("shift-down"), Outcome::Done);
        let selection = shell
            .text_selection(WindowKind::Viewer)
            .expect("выделение в hex");
        assert!(selection.chars > 0);
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert!(
            shell
                .last_clipboard()
                .is_some_and(|text| text.contains("00000000")),
            "выделенная строка дампа: {:?}",
            shell.last_clipboard()
        );

        // «Двоичный» — строки по 64 знака, каретка и выделение те же.
        assert_eq!(shell.viewer_set_mode("binary"), Outcome::Done);
        assert_eq!(shell.press("f6"), Outcome::Done);
        assert_eq!(shell.press("shift-end"), Outcome::Done);
        let selection = shell
            .text_selection(WindowKind::Viewer)
            .expect("выделение в двоичном");
        assert_eq!(selection.lines, 1);
        assert_eq!(selection.chars, 64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Файл исчез после открытия: ошибка чтения диапазона — видимая строка
    /// в обоих дамповых видах, а не пустой экран, неотличимый от конца файла.
    #[test]
    fn a_read_error_in_the_dump_is_a_visible_row_not_an_empty_screen() {
        for mode in ["hex", "binary"] {
            let dir = work_dir(&format!("viewer-dump-read-error-{mode}"));
            let path = dir.join("dump.bin");
            std::fs::write(&path, (0u8..=63).collect::<Vec<_>>()).expect("файл");
            let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
            shell.settle_scans();
            assert!(matches!(shell.open_view_path(&path), Outcome::Done));
            assert_eq!(shell.viewer_set_mode(mode), Outcome::Done);
            std::fs::remove_file(&path).expect("удалить файл под просмотром");

            let rows = shell.viewer_rows();
            assert!(
                rows.iter().any(|row| row.text.contains("ошибка чтения")),
                "режим {mode}: строка ошибки на экране, а не пустота: {rows:?}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Меню окна — как меню панелей: `F10` раскрывает, стрелки ходят по выбираемым строкам
    /// (мимо `✗`, разделителей и подписей), `Enter` жмёт и сворачивает, `Esc`/`F10` сворачивают
    /// без действия; `←`/`→` переводят на соседний раздел. Строки — `MenuLine` того же компонента.
    #[test]
    fn the_window_menu_opens_by_f10_walks_by_arrows_and_runs_by_enter() {
        use tn_core::winmenu::WindowKind;
        let dir = work_dir("viewer-menu-keys");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.join(name), format!("{name}\n")).expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        assert!(
            !shell.window_menu_is_open(WindowKind::Viewer),
            "окно открылось — меню скрыто"
        );
        assert_eq!(
            shell.press("down"),
            Outcome::Done,
            "стрелка при скрытом меню — прокрутка окна, не меню"
        );
        assert_eq!(shell.press("f10"), Outcome::Done);
        assert!(shell.window_menu_is_open(WindowKind::Viewer));
        assert_eq!(shell.window_menu_item(WindowKind::Viewer), None);
        // «Файл»: 0 — `✗ Открыть…`, 1 — «Сохранить как…», 2 — «Следующий файл».
        assert_eq!(shell.press("down"), Outcome::Done);
        assert_eq!(
            shell.window_menu_item(WindowKind::Viewer),
            Some(1),
            "мимо `✗`"
        );
        assert_eq!(shell.press("down"), Outcome::Done);
        assert_eq!(shell.window_menu_item(WindowKind::Viewer), Some(2));
        // `Enter` жмёт «Следующий файл» и сворачивает меню.
        assert_eq!(shell.press("enter"), Outcome::Done);
        assert!(!shell.window_menu_is_open(WindowKind::Viewer));
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("b.txt"))
        );
        // `←`/`→` — соседний раздел; строки — `MenuLine` с клавишей и `✗` без номера.
        assert_eq!(shell.press("f10"), Outcome::Done);
        assert_eq!(shell.press("right"), Outcome::Done);
        let lines = shell.window_menu_lines(WindowKind::Viewer);
        assert!(
            lines
                .iter()
                .any(|line| line.title.contains("Копировать как текст")
                    && line.key.as_deref() == Some("Ctrl+C")
                    && line.item.is_some()),
            "{lines:?}"
        );
        // «Выделить всё» больше не `✗`: каретка и выделение просмотра работают.
        let select_all = lines
            .iter()
            .find(|line| line.title.contains("Выделить всё"))
            .expect("пункт меню");
        assert!(
            !select_all.missing
                && select_all.key.as_deref() == Some("Ctrl+A")
                && select_all.item.is_some(),
            "{select_all:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.title.is_empty() && line.key.is_none() && !line.missing),
            "разделитель — пустая строка без клавиши"
        );
        assert_eq!(shell.press("left"), Outcome::Done);
        // Мышь: наведение ставит курсор на выбираемую строку, на `✗` — отказ.
        assert_eq!(
            shell.window_menu_select(WindowKind::Viewer, 2),
            Outcome::Done
        );
        assert!(shell.window_menu_lines(WindowKind::Viewer)[2].selected);
        assert_eq!(
            shell.window_menu_select(WindowKind::Viewer, 4),
            Outcome::Error("menu-not-selectable: 4".to_string())
        );
        // `Esc` сворачивает меню, а не окно; без курсора `Enter` отказывает.
        assert_eq!(shell.press("escape"), Outcome::Done);
        assert!(shell.viewer().is_some(), "окно остаётся");
        assert_eq!(shell.press("f10"), Outcome::Done);
        assert_eq!(
            shell.press("enter"),
            Outcome::Error("menu-no-selection".to_string())
        );
        assert_eq!(
            shell.press("f10"),
            Outcome::Done,
            "повторный `F10` сворачивает"
        );
        assert!(!shell.window_menu_is_open(WindowKind::Viewer));
        assert_eq!(
            shell.window_menu_run(WindowKind::Viewer),
            Outcome::Error("menu-closed".to_string())
        );
        // У правки меню своё: раскрытие в `F3` не трогает `F4`.
        assert!(!shell.window_menu_is_open(WindowKind::Editor));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Меню просмотра — карта Lister: «Файл → Следующий файл» листает файлы, `✗ Печать…` не жмёт
    /// `Ctrl+P` (в Lister это печать, у нас — предыдущий файл), а «Вид → Переносить строки» стоит
    /// с `✓`, пока перенос включён, и переключает его той же клавишей.
    #[test]
    fn the_viewer_menu_presses_our_keys_where_lister_has_its_points() {
        use tn_core::winmenu::WindowKind;
        let dir = work_dir("viewer-lister-menu");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.join(name), format!("{name}\n")).expect("файл");
        }
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert!(matches!(
            shell.open_view_path(&dir.join("a.txt")),
            Outcome::Done
        ));
        let label_of = |entry: &tn_core::winmenu::WindowEntry| match *entry {
            tn_core::winmenu::WindowEntry::Missing { label, .. }
            | tn_core::winmenu::WindowEntry::Key { label, .. }
            | tn_core::winmenu::WindowEntry::Toggle { label, .. } => Some(label),
            _ => None,
        };
        let index = |section: &str, label: &str| {
            tn_core::winmenu::menus(WindowKind::Viewer)
                .iter()
                .find(|menu| menu.id == section)
                .and_then(|menu| {
                    menu.entries
                        .iter()
                        .position(|entry| label_of(entry) == Some(label))
                })
                .unwrap_or_else(|| panic!("в «{section}» нет пункта «{label}»"))
        };
        // «Следующий файл» — наш `Ctrl+N`: файл под курсором сменился.
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "file", index("file", "Следующий файл")),
            Outcome::Done
        );
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("b.txt"))
        );
        // `✗ Печать…` с клавишей `Ctrl+P` ничего не жмёт: файл тот же.
        let print = index("file", "Печать…");
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "file", print),
            Outcome::Error("menu-missing: Печать…".to_string())
        );
        assert_eq!(
            shell.viewer().map(|viewer| viewer.path().to_path_buf()),
            Some(dir.join("b.txt")),
            "✗ не нажимает соседнюю клавишу"
        );
        // Переключатель: отметка из состояния, нажатие — та же `Alt+Z`.
        let toggle = index("view", "Переносить строки");
        let shown = |shell: &Shell| {
            let view = shell
                .window_menus(WindowKind::Viewer)
                .into_iter()
                .find(|menu| menu.id == "view")
                .expect("раздел «Вид»");
            view.items[toggle].label.clone()
        };
        let before = shell.text_wrap;
        let marked = format!("{}Переносить строки", crate::windowmenu::TOGGLE_ON);
        let unmarked = format!("{}Переносить строки", crate::windowmenu::TOGGLE_OFF);
        assert_eq!(
            shown(&shell),
            if before {
                marked.clone()
            } else {
                unmarked.clone()
            }
        );
        assert_eq!(
            shell.window_menu_choose(WindowKind::Viewer, "view", toggle),
            Outcome::Done
        );
        assert_ne!(shell.text_wrap, before, "переключилось");
        assert_eq!(shown(&shell), if before { unmarked } else { marked });
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Двойной клик по слову даёт счётчик вхождений и подпись футера,
    /// а не просто выделение. Считает модель — окно только красит.
    #[test]
    fn a_double_click_counts_the_occurrences_of_the_word() {
        let (mut shell, _) = shell_with_viewer("viewer-word", b"foo bar\nfoo\nbaz foo\n");
        assert_eq!(
            shell.viewer_pointer_click(0, 1, 2),
            Outcome::Done,
            "двойной клик по foo"
        );
        let (word, matches) = shell.viewer_word().expect("слово под выделением");
        assert_eq!(word, "foo");
        assert_eq!(matches.len(), 3, "три вхождения: {matches:?}");
        assert_eq!(matches[0], (0, 0));
        assert_eq!(matches[2], (2, 4));
        let state = shell.state_json();
        assert!(state.contains("\"label\":\"слово foo: 3\""), "{state}");
        // Выделение куска, а не слова, счётчика не даёт: подсвечивать половину файла незачем.
        shell.viewer_pointer_click(0, 0, 1);
        shell.viewer_pointer_drag(0, 7);
        assert!(shell.viewer_word().is_none(), "выделено не слово");
    }

    /// Строки для рисок на треке берутся из совпадений поиска — без повторов.
    #[test]
    fn the_track_marks_are_the_lines_of_the_search_matches() {
        let (mut shell, _) = shell_with_viewer("viewer-track-marks", b"foo foo\nbar\nfoo\n");
        assert_eq!(shell.viewer_search("foo"), Outcome::Done);
        assert_eq!(
            shell.viewer_track_lines(),
            vec![0, 2],
            "две строки, три вхождения"
        );
        let state = shell.state_json();
        assert!(state.contains("\"track\":{\"matches\":[0,2]"), "{state}");
    }

    /// Протяжка за нижний край прокручивает окно на строку и дотягивает
    /// выделение до последней видимой строки. Без нажатия автопрокрутки нет: тянуть нечего.
    #[test]
    fn dragging_past_the_edge_scrolls_the_viewer_and_keeps_the_selection() {
        let text = (0..40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (mut shell, _) = shell_with_viewer("viewer-drag-edge", text.as_bytes());
        shell.set_viewer_rows(Some(10));
        assert_eq!(
            shell.viewer_auto_scroll(1),
            Outcome::Error("not-dragging".to_string()),
            "до нажатия тянуть нечего"
        );
        assert_eq!(shell.viewer_pointer_click(0, 0, 1), Outcome::Done, "нажали");
        assert!(shell.text_dragging(), "модель знает, что тянут");
        assert_eq!(shell.viewer_auto_scroll(1), Outcome::Done);
        let viewer = shell.viewer().expect("открыт");
        assert_eq!(viewer.scroll(), 1, "окно сдвинулось на строку");
        let caret = shell.viewer_cursor().expect("каретка");
        assert_eq!(caret.0, 10, "каретка дотянула до последней видимой строки");
        assert!(shell.text_drag_end(), "кнопку отпустили");
        assert_eq!(
            shell.viewer_auto_scroll(1),
            Outcome::Error("not-dragging".to_string())
        );
    }

    /// Колонка оглавления — флаг модели и те же заголовки, что у списка.
    #[test]
    fn the_outline_column_is_model_state_with_the_same_headings() {
        let dir = work_dir("viewer-outline-column");
        let file = dir.join("doc.md");
        std::fs::write(&file, b"# One\ntext\n## Two\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_view_path(&file), Outcome::Done);
        assert!(!shell.viewer_outline_column(), "по умолчанию колонки нет");
        assert_eq!(shell.toggle_outline_column(), Outcome::Done);
        assert!(shell.viewer_outline_column());
        let rows = shell.viewer_outline_rows();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0], (1, 1, "One".to_string()));
        assert_eq!(rows[1], (3, 2, "Two".to_string()));
        let state = shell.state_json();
        assert!(state.contains("\"outline_column\":true"), "{state}");
        assert_eq!(shell.toggle_outline_column(), Outcome::Done);
        assert!(!shell.viewer_outline_column());
        // Явная дверь не переключает, а ставит: протокол не обязан знать, что было до него.
        assert_eq!(shell.viewer_outline_column_set(true), Outcome::Done);
        assert!(shell.viewer_outline_column());
        assert_eq!(shell.viewer_outline_column_set(true), Outcome::Done);
        assert!(
            shell.viewer_outline_column(),
            "повторное `on` — не переключение"
        );
        assert_eq!(shell.viewer_outline_column_set(false), Outcome::Done);
        assert!(!shell.viewer_outline_column());
        assert_eq!(shell.viewer_close(), Outcome::Done);
        assert_eq!(
            shell.viewer_outline_column_set(true),
            Outcome::Error("no-viewer".to_string())
        );
    }
}
