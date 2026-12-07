//! Состояние, которое у просмотра и правки одно и то же.
//!
//! Сливать окна в один тип незачем: разница не в признаке «только чтение», а в
//! возможностях — у просмотра hex-дамп, карточка картинки, классы лога, у правки
//! каретка, отмена и проверка. Одинаково другое: путь, окно прокрутки, запрос поиска,
//! кодировка, концы строк и «файл прочитан не весь» — это и есть `TextWindow`; своё
//! наполнение каждое держит при себе. Прокрутка считается здесь же: одна арифметика на
//! два окна (правило то же, что в `tn_core::textwin`).
//!
//! Сессия текста — тоже здесь: совпадения поиска и текущее из них, слово под
//! выделением с его вхождениями, флаг протяжки. Каретка правки при этом остаётся
//! в `Buffer`, а возможности окон (hex, разметка и ANSI у просмотра; проверка,
//! скобки и HEX-палитра у правки) — при своих структурах: един движок навигации
//! по тексту, а не один тип окна.

use super::*;

/// Общее состояние окна текста: файл, окно, поиск, кодировка, концы строк.
pub(crate) struct TextWindow {
    path: PathBuf,
    /// Верх окна: с какой строки начинается экран.
    scroll: usize,
    /// Сдвиг по горизонтали, в знаках: `Alt+←`/`Alt+→`. Живёт здесь, потому что
    /// «начало строки срезано» — свойство окна, а не одного просмотра; у правки его прежде не было.
    hscroll: usize,
    /// Запрос поиска: им же заполняется форма, его повторяют `F3` и `n`.
    query: String,
    /// Совпадения последнего поиска: вхождения `(строка, колонка)` с нуля.
    /// Один смысл на оба окна — по этим вхождениям листают и просмотр, и правка.
    pub(super) matches: Vec<(usize, usize)>,
    /// Где мы внутри `matches`: `None` — поиска не было или он ничего не нашёл.
    pub(super) current: Option<usize>,
    /// Слово под выделением и его вхождения в показанный текст: футеру — счётчик,
    /// тексту — мягкая подсветка. Пересчитываются при смене слова, а не в каждом кадре.
    pub(super) word: Option<String>,
    pub(super) word_matches: Vec<(usize, usize)>,
    /// Тянем выделение мышью: без этого флага автопрокрутка не знает, чья это протяжка.
    pub(super) dragging: bool,
    encoding: tn_fs::TextEncoding,
    line_ending: tn_fs::LineEnding,
    /// В файле концы строк разные (`CRLF` и `LF` вперемешку): показываем `CRLF+LF`, а запись
    /// спрашивает, к какому стилю привести, вместо молчаливого переписывания (`F4-17`).
    mixed: bool,
    /// Концы строк файла по номерам строк — для записи «как было»: смешанный файл
    /// остаётся смешанным, а не сводится к одному стилю (`F4-17`).
    eols: Vec<tn_fs::LineEnding>,
    /// Метка файла, принятая кнопкой «Игнорировать»: второй раз о ней не сообщаем.
    /// Живёт в общем слое, потому что вопрос «файл изменили снаружи» у обоих окон один.
    ignored_stamp: Option<tn_fs::FileStamp>,
    /// Файл больше предела чтения: показано начало, и окно об этом говорит.
    truncated: bool,
}

impl Shell {
    /// Кнопку мыши отпустили: протяжка в текстовом окне кончилась — у того окна, где она была.
    /// `true` — протяжка действительно шла.
    pub fn text_drag_end(&mut self) -> bool {
        let mut was = false;
        if let Some(viewer) = self.viewer.as_mut() {
            was |= viewer.end_drag();
        }
        if let Some(editor) = self.editor.as_mut() {
            was |= editor.end_drag();
        }
        was
    }

    /// Тянем выделение мышью в текстовом окне прямо сейчас.
    pub fn text_dragging(&self) -> bool {
        self.viewer.as_ref().is_some_and(|viewer| viewer.dragging())
            || self.editor.as_ref().is_some_and(|editor| editor.dragging())
    }

    /// Снимок шапки и футера окна текста: одна модель для окна, протокола и `state` (`F4-19`).
    ///
    /// Поля берутся из своего источника у каждого окна, но наружу отдаются одинаково: заголовок,
    /// футер и `state.viewer`/`state.editor` печатают именно этот снимок, поэтому «в окне одно,
    /// в протоколе другое» больше не может случиться по построению.
    pub fn text_header(
        &self,
        kind: tn_core::winmenu::WindowKind,
    ) -> Option<tn_core::textwin::TextHeader> {
        match kind {
            tn_core::winmenu::WindowKind::Viewer => {
                let viewer = self.viewer.as_ref()?;
                let image = viewer.image_info().map(|info| info.label());
                Some(tn_core::textwin::TextHeader {
                    name: viewer.label(),
                    builtin: viewer.builtin().map(|sheet| sheet.id()),
                    image,
                    lines: viewer.line_count(),
                    lines_total: viewer.lines_total(),
                    bytes: viewer.bytes(),
                    encoding: viewer.encoding().label(),
                    encoding_auto: self.viewer_encoding.is_none(),
                    line_ending: viewer.line_ending_id(),
                    mode: viewer.mode().id(),
                    markup: viewer.has_markup(),
                    raw: viewer.raw(),
                    binary: viewer.binary(),
                    // Просмотр ничего не пишет: `dirty`, «изменён» и «только чтение»
                    // у него всегда `false` — но поля есть, как у правки.
                    dirty: false,
                    truncated: viewer.truncated(),
                    read_only: false,
                    external_change: viewer.external_change,
                    zoom: self.text_zoom,
                    wrap: self.text_wrap,
                    specials: self.text_specials,
                    row: viewer.scroll() + 1,
                    col: None,
                    matches: viewer.matches(),
                    current: viewer.current_match(),
                    hit: viewer.hit(),
                    stats: Some(viewer.stats_label()),
                    // Выделение просмотра — из его каретки и якоря (`F3-13`): то же
                    // поле и тот же счёт, что у правки.
                    selection: viewer.selection(),
                })
            }
            tn_core::winmenu::WindowKind::Editor => {
                let editor = self.editor.as_ref()?;
                let (row, col) = editor.cursor();
                Some(tn_core::textwin::TextHeader {
                    name: editor.path().display().to_string(),
                    builtin: None,
                    image: None,
                    lines: editor.buffer().line_count(),
                    lines_total: editor.lines_total(),
                    bytes: editor.buffer().byte_len() as u64,
                    encoding: editor.encoding().label(),
                    encoding_auto: editor.encoding_auto(),
                    line_ending: editor.line_ending_id(),
                    // У правки вид показа один — текст: буфер не умеет hex и картинки.
                    mode: "text",
                    markup: false,
                    raw: false,
                    binary: false,
                    dirty: editor.is_dirty(),
                    truncated: editor.truncated(),
                    read_only: editor.readonly,
                    external_change: editor.external_change,
                    zoom: self.text_zoom,
                    wrap: self.text_wrap,
                    specials: self.text_specials,
                    row: row + 1,
                    col: Some(col),
                    matches: editor.matches(),
                    current: editor.current_match(),
                    hit: editor.hit(),
                    stats: None,
                    selection: editor.buffer().selection().map(|(start, end)| {
                        tn_core::textwin::TextSelection {
                            start,
                            end,
                            chars: editor.buffer().selected_chars(),
                            lines: end.0 - start.0 + 1,
                            words: editor
                                .buffer()
                                .selected_text()
                                .map(|text| text.split_whitespace().count())
                                .unwrap_or(0),
                        }
                    }),
                })
            }
        }
    }

    /// Имя файла для **заголовка окна** (полоса ОС и панель задач): путь целиком остаётся
    /// в шапке окна, а сюда идёт одно имя.
    ///
    /// Человек увидел это на живой машине: длинный путь занимал всю правую часть полосы и
    /// выдавливал кнопки окна за край. Заголовок окна — не место для пути; там его всё равно
    /// не прочитать, а кнопки «свернуть/развернуть/закрыть» должны быть на месте.
    pub fn text_window_title(&self, kind: tn_core::winmenu::WindowKind) -> Option<String> {
        let header = self.text_header(kind)?;
        // У справки пути нет: её название и есть имя (`Path::file_name` его не тронет).
        let name = std::path::Path::new(&header.name)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| header.name.clone());
        Some(name)
    }

    /// Выделение окна одной дверью: у правки — из буфера, у просмотра — из каретки и
    /// якоря. Один формат для `state`, буфера обмена и футера (`F3-13`).
    pub fn text_selection(
        &self,
        kind: tn_core::winmenu::WindowKind,
    ) -> Option<tn_core::textwin::TextSelection> {
        self.text_header(kind).and_then(|header| header.selection)
    }

    /// Выделение просмотра — та же дверь, что `text_selection(Viewer)`.
    pub fn viewer_selection(&self) -> Option<tn_core::textwin::TextSelection> {
        self.text_selection(tn_core::winmenu::WindowKind::Viewer)
    }

    /// Где стоит каретка просмотра; `None` — текстовый курсор выключен (`F6`).
    pub fn viewer_cursor(&self) -> Option<(usize, usize)> {
        self.viewer.as_ref().and_then(|viewer| viewer.cursor())
    }

    /// Куда идёт клавиша без приставки и что называет `state.text.focus`.
    pub fn text_focus(&self) -> Option<tn_core::winmenu::WindowKind> {
        self.text_focus
    }

    /// Запомнить окно, которому принадлежит следующая клавиша: так делают `view open`,
    /// `edit open` и `key @viewer …`.
    pub(crate) fn set_text_focus(&mut self, kind: Option<tn_core::winmenu::WindowKind>) {
        self.text_focus = kind;
    }

    /// Один переход к строке на два окна: `12` — строка, `0x1A40` — смещение
    /// у просмотра (в правке честный отказ: буфер не hex), отказ `line-out-of-range` общий.
    pub fn goto_text(&mut self, kind: tn_core::winmenu::WindowKind, input: &str) -> Outcome {
        let text = input.trim();
        if text.is_empty() {
            return Outcome::Error("bad-line: empty".to_string());
        }
        let hex = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .or_else(|| text.strip_prefix('#'))
            .is_some();
        match kind {
            tn_core::winmenu::WindowKind::Viewer => self.viewer_goto(text),
            tn_core::winmenu::WindowKind::Editor => {
                // Смещение — свойство hex-дампа, а не буфера правки: там строки, а не байты.
                if hex {
                    return Outcome::Error("not-hex-view".to_string());
                }
                match text.parse::<usize>() {
                    Ok(line) => self.editor_goto_line(line),
                    Err(_) => Outcome::Error("bad-line: not-a-number".to_string()),
                }
            }
        }
    }

    /// Один опрос отпечатка файла на два окна: у просмотра и правки это одно
    /// правило — «метка не та, и её не принимали кнопкой „Игнорировать“».
    pub fn watch_text_now(&mut self, kind: tn_core::winmenu::WindowKind) -> bool {
        let changed = match kind {
            tn_core::winmenu::WindowKind::Viewer => {
                let Some(viewer) = self.viewer.as_mut() else {
                    return false;
                };
                // У справки нет файла: «изменился снаружи» означало бы «файла нет»,
                // и окно врало бы баннером на каждом кадре.
                if viewer.builtin().is_some() {
                    viewer.external_change = false;
                    return false;
                }
                match tn_fs::file_stamp(viewer.path()) {
                    Ok(stamp) => {
                        Some(stamp) != viewer.stamp() && Some(stamp) != viewer.ignored_stamp()
                    }
                    // Файл исчез — это тоже изменение снаружи.
                    Err(_) => true,
                }
            }
            tn_core::winmenu::WindowKind::Editor => {
                let Some(editor) = self.editor.as_mut() else {
                    return false;
                };
                // Принятую метку не показываем второй раз: человек уже ответил.
                match tn_fs::file_stamp(editor.path()) {
                    Ok(stamp) => stamp != editor.stamp() && Some(stamp) != editor.ignored_stamp(),
                    Err(_) => true,
                }
            }
        };
        match kind {
            tn_core::winmenu::WindowKind::Viewer => {
                if let Some(viewer) = self.viewer.as_mut() {
                    viewer.external_change = changed;
                }
            }
            tn_core::winmenu::WindowKind::Editor => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.external_change = changed;
                }
            }
        }
        changed
    }

    /// Тот же опрос, но не чаще `WATCH_EVERY`: его двигает кадр.
    pub fn poll_text_watch(&mut self, kind: tn_core::winmenu::WindowKind) -> bool {
        let now = Instant::now();
        let last = match kind {
            tn_core::winmenu::WindowKind::Viewer => {
                if self.viewer.is_none() {
                    return false;
                }
                self.last_viewer_watch
            }
            tn_core::winmenu::WindowKind::Editor => {
                if self.editor.is_none() {
                    return false;
                }
                self.last_editor_watch
            }
        };
        if now.duration_since(last) < WATCH_EVERY {
            return false;
        }
        match kind {
            tn_core::winmenu::WindowKind::Viewer => self.last_viewer_watch = now,
            tn_core::winmenu::WindowKind::Editor => self.last_editor_watch = now,
        }
        self.watch_text_now(kind)
    }

    /// Невидимые символы для показа: пробел `·`, табуляция `→`, конец строки `¶`.
    /// Одна дверь на оба окна — как у переноса и кегля (`F4-19`, флаг `text_specials`).
    pub(crate) fn specials_text(&self, text: &str) -> String {
        if !self.text_specials {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len() + 1);
        for ch in text.chars() {
            out.push(match ch {
                ' ' => '·',
                '\t' => '→',
                other => other,
            });
        }
        out.push('¶');
        out
    }
}

impl TextWindow {
    pub(crate) fn new(
        path: PathBuf,
        encoding: tn_fs::TextEncoding,
        line_ending: tn_fs::LineEnding,
        truncated: bool,
    ) -> Self {
        Self {
            path,
            scroll: 0,
            hscroll: 0,
            query: String::new(),
            matches: Vec::new(),
            current: None,
            word: None,
            word_matches: Vec::new(),
            dragging: false,
            encoding,
            line_ending,
            mixed: false,
            eols: Vec::new(),
            ignored_stamp: None,
            truncated,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn scroll(&self) -> usize {
        self.scroll
    }

    pub(crate) fn hscroll(&self) -> usize {
        self.hscroll
    }

    pub(crate) fn set_hscroll(&mut self, hscroll: usize) {
        self.hscroll = hscroll;
    }

    /// Сдвинуть окно по горизонтали: `Alt+←`/`Alt+→`. `false` — сдвигать некуда, и это честный
    /// отказ, а не тишина. `limit` — длина самой длинной строки: дальше двигать нечего.
    pub(crate) fn shift_horizontal(&mut self, delta: isize, limit: usize) -> bool {
        let next = if delta < 0 {
            self.hscroll.saturating_sub(delta.unsigned_abs())
        } else {
            (self.hscroll + delta as usize).min(limit)
        };
        if next == self.hscroll {
            return false;
        }
        self.hscroll = next;
        true
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    pub(crate) fn encoding(&self) -> tn_fs::TextEncoding {
        self.encoding
    }

    pub(crate) fn line_ending(&self) -> tn_fs::LineEnding {
        self.line_ending
    }

    /// Концы строк разные: `true` — в файле и `CRLF`, и `LF`.
    pub(crate) fn mixed(&self) -> bool {
        self.mixed
    }

    pub(crate) fn set_mixed(&mut self, mixed: bool) {
        self.mixed = mixed;
    }

    /// Метка, которую человек принял кнопкой «Игнорировать».
    pub(crate) fn ignored_stamp(&self) -> Option<tn_fs::FileStamp> {
        self.ignored_stamp
    }

    /// Принять текущую метку файла: баннер гаснет, пока файл не изменится снова.
    pub(crate) fn ignore_stamp(&mut self, stamp: Option<tn_fs::FileStamp>) {
        self.ignored_stamp = stamp;
    }

    /// Концы строк файла по номерам строк.
    pub(crate) fn eols(&self) -> &[tn_fs::LineEnding] {
        &self.eols
    }

    /// Что легло в файл: один признак и одна карта концов строк — из записи, а не из догадки.
    pub(crate) fn set_line_info(&mut self, mixed: bool, eols: Vec<tn_fs::LineEnding>) {
        self.mixed = mixed;
        self.eols = eols;
    }

    /// Концы строк так, как их называет `state`: `mixed` или метка одного стиля.
    pub(crate) fn line_ending_id(&self) -> &'static str {
        if self.mixed {
            "mixed"
        } else {
            self.line_ending.label()
        }
    }

    /// Концы строк так, как их видит человек в заголовке: `CRLF+LF` вместо `CRLF`.
    pub(crate) fn line_ending_label(&self) -> &'static str {
        if self.mixed {
            "CRLF+LF"
        } else {
            self.line_ending.label()
        }
    }

    /// Новый путь после «Сохранить как…»: окно продолжает смотреть на новый файл.
    pub(crate) fn set_path(&mut self, path: PathBuf) {
        self.path = path;
    }

    pub(crate) fn truncated(&self) -> bool {
        self.truncated
    }

    pub(crate) fn set_scroll(&mut self, scroll: usize) {
        self.scroll = scroll;
    }

    pub(crate) fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
    }

    pub(crate) fn set_encoding(&mut self, encoding: tn_fs::TextEncoding) {
        self.encoding = encoding;
    }

    pub(crate) fn set_line_ending(&mut self, line_ending: tn_fs::LineEnding) {
        self.line_ending = line_ending;
    }

    /// Прокрутка с ограничением: колесо не уезжает в пустоту.
    ///
    /// `line_count` считает само окно — у просмотра и правки разные источники
    /// числа строк (файл против буфера), а предел один.
    pub(crate) fn scroll_by(&mut self, delta: isize, visible: usize, line_count: usize) {
        let last = line_count.saturating_sub(visible.max(1));
        self.scroll = tn_core::textwin::clamp_scroll(self.scroll, delta, last);
    }

    /// Найденная строка встаёт в середину окна: сверху и снизу остаётся контекст.
    pub(crate) fn scroll_to(&mut self, line: usize, visible: usize, line_count: usize) {
        let last = line_count.saturating_sub(visible.max(1));
        self.scroll = tn_core::textwin::centered_scroll(line, visible, last);
    }

    /// Окно подтягивается к каретке, а не наоборот: `follow_cursor` правки.
    pub(crate) fn scroll_to_cursor(&mut self, row: usize, visible: usize, line_count: usize) {
        let visible = visible.max(1);
        let last = line_count.saturating_sub(visible);
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + visible {
            self.scroll = row + 1 - visible;
        }
        self.scroll = self.scroll.min(last);
    }

    /// Совпадения поиска одним числом — как их называет `state` и футер.
    pub(crate) fn matches_count(&self) -> usize {
        self.matches.len()
    }

    /// Текущее совпадение с единицы: `None` — поиска не было или он ничего не нашёл.
    pub(crate) fn current_match(&self) -> Option<usize> {
        self.current.map(|index| index + 1)
    }

    /// Строка текущего совпадения с единицы — куда смотрит окно после шага.
    pub(crate) fn hit(&self) -> Option<usize> {
        self.current
            .and_then(|index| self.matches.get(index).copied())
            .map(|(row, _)| row + 1)
    }

    /// Первое совпадение — точка, куда встаёт каретка правки после поиска.
    pub(crate) fn first_match(&self) -> Option<(usize, usize)> {
        self.matches.first().copied()
    }

    /// Совпадение по индексу списка.
    pub(crate) fn match_at(&self, index: usize) -> Option<(usize, usize)> {
        self.matches.get(index).copied()
    }

    /// Поиск окончен: запрос пуст, совпадений нет, текущего нет.
    pub(crate) fn clear_search(&mut self) {
        self.query.clear();
        self.matches.clear();
        self.current = None;
    }

    /// Положить новый список совпадений и встать на первое. `Some(count)` — сколько
    /// нашлось, `None` — ничего: вызывающий решает, что показать человеку.
    pub(crate) fn store_matches(&mut self, matches: Vec<(usize, usize)>) -> Option<usize> {
        let count = matches.len();
        self.current = if count == 0 { None } else { Some(0) };
        self.matches = matches;
        (count != 0).then_some(count)
    }

    /// Заменить список совпадений, не трогая текущее: правка пересчитывает их на
    /// каждый шаг от каретки, а не от индекса.
    pub(crate) fn replace_matches(&mut self, matches: Vec<(usize, usize)>) {
        self.matches = matches;
    }

    /// Шаг по списку совпадений по кругу (`n`/`N`): индекс через `textwin::step_index`,
    /// окно центрирует вызывающий — ему нужна строка вхождения.
    pub(crate) fn step_index_in(&mut self, delta: isize) -> Option<usize> {
        let index = tn_core::textwin::step_index(self.current, delta, self.matches.len())?;
        self.current = Some(index);
        Some(index)
    }

    /// Слово под выделением: `None` — выделения нет или в нём нет слова.
    pub(crate) fn selected_word(&self) -> Option<&str> {
        self.word.as_deref()
    }

    /// Вхождения слова под выделением в показанный текст — `(строка, колонка)` с нуля.
    pub(crate) fn word_matches(&self) -> &[(usize, usize)] {
        &self.word_matches
    }

    /// Пересчитать вхождения слова: дорого только при смене слова, протяжка внутри
    /// одного слова текст не перечитывает. Строки даёт вызывающий — у просмотра это
    /// показанный текст, у правки строки буфера.
    pub(crate) fn refresh_word(&mut self, word: Option<String>, lines: &[String]) {
        self.refresh_word_iter(word, lines.iter().map(|line| line.as_str()));
    }

    /// То же по итератору строк: показанный текст отдаётся по строке, и весь
    /// документ списком не собирается. Слово не сменилось — итератор не трогаем.
    pub(crate) fn refresh_word_iter(
        &mut self,
        word: Option<String>,
        lines: impl Iterator<Item = impl AsRef<str>>,
    ) {
        if word == self.word {
            return;
        }
        self.word_matches = match word.as_deref() {
            Some(word) => tn_core::textwin::match_positions_iter(lines, word),
            None => Vec::new(),
        };
        self.word = word;
    }

    /// Нажатие в тексте начинает протяжку: с этого места автопрокрутка за краем законна.
    pub(crate) fn begin_drag(&mut self) {
        self.dragging = true;
    }

    /// Кнопку отпустили — протяжка кончилась. `true` — она была.
    pub(crate) fn end_drag(&mut self) -> bool {
        let was = self.dragging;
        self.dragging = false;
        was
    }

    /// Тянем выделение мышью прямо сейчас.
    pub(crate) fn is_dragging(&self) -> bool {
        self.dragging
    }
}
