//! Состояние, которое у просмотра и правки одно и то же.
//!
//! Сливать окна в один тип незачем: разница не в признаке «только чтение», а в
//! возможностях — у просмотра hex-дамп, карточка картинки, классы лога, у правки
//! каретка, отмена и проверка. Одинаково другое: путь, окно прокрутки, запрос поиска,
//! кодировка, концы строк и «файл прочитан не весь» — это и есть `TextWindow`; своё
//! наполнение каждое держит при себе. Прокрутка считается здесь же: одна арифметика на
//! два окна (правило то же, что в `tn_core::textwin`).

use super::*;

/// Общее состояние окна текста: файл, окно, поиск, кодировка, концы строк.
pub(crate) struct TextWindow {
    path: PathBuf,
    /// Верх окна: с какой строки начинается экран.
    scroll: usize,
    /// Запрос поиска: им же заполняется форма, его повторяют `F3` и `n`.
    query: String,
    encoding: tn_fs::TextEncoding,
    line_ending: tn_fs::LineEnding,
    /// Файл больше предела чтения: показано начало, и окно об этом говорит.
    truncated: bool,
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
            query: String::new(),
            encoding,
            line_ending,
            truncated,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn scroll(&self) -> usize {
        self.scroll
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
}

impl Shell {
    /// Выделение окна текста — одно на просмотр и правку, в одном формате:
    /// `start`/`end` `(строка, колонка)` в символах, плюс `chars`, `lines`, `words`.
    /// Окно и `state` читают отсюда; второй арифметики нет.
    pub fn text_selection(
        &self,
        kind: tn_core::winmenu::WindowKind,
    ) -> Option<tn_core::textwin::TextSelection> {
        match kind {
            tn_core::winmenu::WindowKind::Editor => {
                let editor = self.editor.as_ref()?;
                let (start, end) = editor.buffer().selection()?;
                let text = editor.buffer().selected_text()?;
                tn_core::textwin::TextSelection::new(start, end, &text)
            }
            tn_core::winmenu::WindowKind::Viewer => {
                self.viewer.as_ref().and_then(|viewer| viewer.selection())
            }
        }
    }

    /// Выделение просмотра — та же дверь, что `text_selection(Viewer)`.
    pub fn viewer_selection(&self) -> Option<tn_core::textwin::TextSelection> {
        self.text_selection(tn_core::winmenu::WindowKind::Viewer)
    }

    /// Где стоит каретка просмотра; `None` — текстовый курсор выключен (`F6`).
    pub fn viewer_cursor(&self) -> Option<(usize, usize)> {
        self.viewer.as_ref().and_then(|viewer| viewer.cursor())
    }
}
