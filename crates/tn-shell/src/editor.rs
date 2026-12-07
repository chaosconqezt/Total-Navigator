//! Правка `F4`: модель окна и методы оболочки, которые его открывают и ведут.
//!
//! Здесь `Editor`, открытие окна, набор и клавиши, сохранение и перечитывание,
//! кодировка и концы строк, палитра цветов, автопроверка JSON/TOML и `render_editor`.
//! Общее с просмотром лежит не здесь: путь, окно, поиск, кодировка — `TextWindow`
//! (`textwindow.rs`), строка окна, зум и перенос — ядро и `viewer.rs`, рамка —
//! `TextScreen` (`textscreen.rs`). Своё у правки: буфер, каретка, отмена, проверка,
//! запись. Файл — часть `tn-shell`: `use super::*` даёт ядро оболочки.

use super::*;

/// Вопрос сохраняет исходную причину и называет возможный остаток после отказа записи.
fn editor_overwrite_question(name: &str, error: &tn_fs::FsError) -> Dialog {
    let mut question = Dialog::editor_overwrite(name);
    if let Some(temporary) = error.temporary_path() {
        question.prompt.push_str(&format!(
            "\nПроверьте временное имя: {} (оно могло быть подменено).",
            temporary.display()
        ));
    }
    question
}

/// Отдельный тип отчёта редактора продолжает его отложенное намерение после «Ок».
pub(crate) fn save_warning_dialog(warnings: &[String], editor: bool) -> Option<Dialog> {
    if warnings.is_empty() {
        return None;
    }
    let mut dialog = Dialog::report("Сохранено с предупреждением", warnings.join("\n"), None);
    if editor {
        dialog.kind = DialogKind::EditorSaveWarning;
    }
    Some(dialog)
}

/// Открытый редактор (`F4`).
/// Текст правит `tn_core::edit::Buffer`, файл — `tn_fs::textfile` (та же кодировка и те
/// же концы строк, что были в файле, запись с резервом). Окно и протокол видят одно
/// состояние: строки, курсор, «изменён».
pub struct Editor {
    /// Общее с просмотром: путь, окно, поиск, кодировка, концы строк.
    window: TextWindow,
    buffer: tn_core::edit::Buffer,
    /// Отпечаток файла на момент чтения: по нему видно, что файл изменили снаружи.
    stamp: tn_fs::FileStamp,
    /// Автопроверка JSON/TOML: состояние и признак «текст менялся после неё».
    check: tn_core::check::CheckStatus,
    pub(super) check_pending: bool,
    /// HEX-цвета файла для палитры: цвет и сколько раз он встречается.
    pub(super) colors: Vec<tn_core::color::HexColor>,
    /// Файл изменили снаружи после чтения: предупреждаем до `F2`, а не после.
    /// Контракт `FileWatcher` первой версии — «правку снаружи видно без перечитывания
    /// руками» — держится отпечатком файла раз в `WATCH_EVERY`: без новой зависимости и без
    /// плавающих тестов.
    pub(super) external_change: bool,
    /// Свёртка содержимого, с которым синхронизирован буфер: метки мало, правка
    /// того же размера в ту же секунду её не меняет.
    content_hash: u64,
    /// Байты файла как они лежали на диске: по ним кодировка меняется без
    /// повторного чтения. После первой правки освобождаются: буфер уже свой.
    bytes: Vec<u8>,
    /// Кодировка, которую выбрал человек: `None` — автоопределение при каждом чтении,
    /// как у просмотра (`Shell::viewer_encoding`). Держится отдельно от `window.encoding()`:
    /// там всегда лежит то, чем файл декодирован сейчас.
    encoding_choice: Option<tn_fs::TextEncoding>,
    /// Режим «только чтение»: `F2` и смена концов строк отказывают.
    pub(super) readonly: bool,
    /// Когда текст проверялся в прошлый раз: разбор идёт не на каждую букву.
    pub(super) last_check: Instant,
    /// Где стояла каретка до перехода к ошибке (`F8`): `Shift+F8` возвращает туда.
    problem_return: Option<(usize, usize)>,
    /// Пустой новый буфер («Без имени»), ещё не привязанный к файлу на диске.
    unnamed: bool,
    /// Пара скобок под кареткой. Ищется только когда каретка рядом со скобкой: иначе весь
    /// текст собирался бы на каждое движение.
    bracket: Option<tn_core::brackets::BracketMatch>,
    /// Совпадения устарели: текст менялся после их подсчёта. Ставит
    /// `note_editor_change` (все правки проходят через неё), снимают
    /// пересчёты в `search`/`refresh_matches`. Пока метки нет, `step_match`
    /// листает кэш и не сканирует буфер на каждое нажатие.
    matches_stale: bool,
}

/// Кнопка полосы окна правки `F4`, обогащённая состоянием модели.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolbarItem {
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub enabled: bool,
    pub checked: bool,
    pub stub: bool,
    pub tooltip: String,
}

impl Editor {
    /// Редактор из только что прочитанного файла: буфер, отпечаток и свёртка — из него,
    /// окно и режим только-чтения собирает вызывающий.
    fn from_file(
        window: TextWindow,
        file: &tn_fs::textfile::TextFile,
        encoding_choice: Option<tn_fs::TextEncoding>,
        readonly: bool,
    ) -> Self {
        Self {
            window,
            buffer: tn_core::edit::Buffer::from_text(&file.text),
            stamp: file.stamp,
            check: tn_core::check::CheckStatus::Unsupported,
            check_pending: false,
            colors: Vec::new(),
            external_change: false,
            content_hash: tn_fs::content_hash(&file.bytes),
            bytes: file.bytes.clone(),
            encoding_choice,
            readonly,
            last_check: Instant::now(),
            problem_return: None,
            unnamed: false,
            bracket: None,
            // Окно могло прийти с уже выставленным запросом (перечитание по `F5`),
            // а список совпадений ещё пуст: первый шаг пересчитает честно.
            matches_stale: true,
        }
    }

    /// Запись прошла: буфер синхронизирован с диском — отпечаток и свёртка записанного,
    /// исходные байты больше не нужны, метка «изменён снаружи» снята.
    fn note_written(&mut self, stamp: tn_fs::FileStamp, written_bytes: &[u8]) {
        self.stamp = stamp;
        self.content_hash = tn_fs::content_hash(written_bytes);
        self.bytes.clear();
        self.external_change = false;
        self.window.ignore_stamp(None);
        self.buffer.mark_saved();
    }

    /// Метка файла на момент чтения: по ней `watch_text_now` решает, изменился ли файл.
    pub fn stamp(&self) -> tn_fs::FileStamp {
        self.stamp
    }

    /// Метка, которую человек принял кнопкой «Игнорировать».
    pub fn ignored_stamp(&self) -> Option<tn_fs::FileStamp> {
        self.window.ignored_stamp()
    }

    pub fn path(&self) -> &Path {
        self.window.path()
    }

    pub fn buffer(&self) -> &tn_core::edit::Buffer {
        &self.buffer
    }

    pub fn encoding(&self) -> tn_fs::TextEncoding {
        self.window.encoding()
    }

    /// Кодировка, выбранная человеком: `None` — «определять автоматически».
    pub fn encoding_choice(&self) -> Option<tn_fs::TextEncoding> {
        self.encoding_choice
    }

    /// Кодировку выбирает автоопределитель, а не человек — как `state.viewer.encoding_auto`.
    pub fn encoding_auto(&self) -> bool {
        self.encoding_choice.is_none()
    }

    /// Сколько совпадений нашёл последний поиск (вхождения, а не строки).
    pub fn matches(&self) -> usize {
        self.window.matches_count()
    }

    /// Текущее совпадение с единицы — как `Viewer::current_match`.
    pub fn current_match(&self) -> Option<usize> {
        self.window.current_match()
    }

    /// Строка текущего совпадения с единицы — как `Viewer::hit`.
    pub fn hit(&self) -> Option<usize> {
        self.window.hit()
    }

    pub fn line_ending(&self) -> tn_fs::LineEnding {
        self.window.line_ending()
    }

    /// Концы строк разные (`CRLF` и `LF` вперемешку) — при записи спросим, к какому привести.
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

    /// Сколько строк в файле целиком: `None` — прочитано не всё (`F4-16`).
    pub fn lines_total(&self) -> Option<usize> {
        (!self.window.truncated()).then(|| self.buffer.line_count())
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    pub fn cursor(&self) -> (usize, usize) {
        self.buffer.cursor()
    }

    pub fn scroll(&self) -> usize {
        self.window.scroll()
    }

    pub fn truncated(&self) -> bool {
        self.window.truncated()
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

    /// Слово под выделением: только если выделено ровно слово.
    pub fn selected_word(&self) -> Option<&str> {
        self.window.selected_word()
    }

    /// Вхождения этого слова в буфер — `(строка, колонка)` с нуля.
    pub fn word_matches(&self) -> &[(usize, usize)] {
        self.window.word_matches()
    }

    /// Подпись счётчика для футера: `слово foo: 3`.
    pub fn word_label(&self) -> Option<String> {
        let word = self.window.word.as_deref()?;
        Some(tn_core::textwin::word_label(word, self.window.word_matches.len()))
    }

    /// Строки для рисок на треке: совпадения поиска без повторов. Строку ошибки проверки
    /// окно берёт у `error_line` — это разные вещи, и на треке они разного цвета.
    pub fn track_lines(&self) -> Vec<usize> {
        tn_core::textwin::track_lines(&self.window.matches)
    }

    /// Уровни вложенности видимых строк — направляющие в поле текста.
    /// Считает модель по `indent::depth`, окно только рисует линии.
    pub fn indent_levels(&self, visible: usize) -> Vec<usize> {
        let top = self.window_top(visible.max(1));
        (top..(top + visible.max(1)))
            .map(|row| {
                self.buffer
                    .line(row)
                    .map(|line| tn_core::indent::depth(line, tn_core::indent::TAB_SIZE))
                    .unwrap_or(0)
            })
            .collect()
    }

    /// Пара скобок под кареткой — `((строка, колонка) открывающей, (…) закрывающей)`.
    /// `None` — каретка не рядом со скобкой или пары нет.
    pub fn bracket_pair(&self) -> Option<((usize, usize), (usize, usize))> {
        let pair = self.bracket.as_ref()?;
        let text = self.buffer.text();
        let open = tn_core::textwin::char_position(&text, pair.open.start);
        let close = tn_core::textwin::char_position(&text, pair.close.start);
        Some((open, close))
    }

    /// Пересчитать слово и его вхождения. Дорого только при смене слова.
    pub fn refresh_word_matches(&mut self) {
        let word = self
            .buffer
            .selected_text()
            .as_deref()
            .and_then(tn_core::textwin::selected_word)
            .map(str::to_string);
        if word == self.window.word {
            return;
        }
        self.window.refresh_word(word, self.buffer.lines());
    }

    /// Пересчитать пару скобок: весь текст собирается только если каретка стоит рядом
    /// со скобкой — иначе это была бы работа на каждое движение стрелкой.
    pub fn refresh_bracket(&mut self) {
        let (row, col) = self.buffer.cursor();
        let Some(line) = self.buffer.line(row) else {
            self.bracket = None;
            return;
        };
        let chars: Vec<char> = line.chars().collect();
        let near = chars.get(col).copied().or_else(|| {
            col.checked_sub(1)
                .and_then(|index| chars.get(index).copied())
        });
        let is_bracket = matches!(near, Some('(' | ')' | '[' | ']' | '{' | '}'));
        if !is_bracket {
            self.bracket = None;
            return;
        }
        let text = self.buffer.text();
        let caret = tn_core::textwin::byte_offset(self.buffer.lines(), row, col);
        self.bracket = tn_core::brackets::find_match(&text, caret);
    }

    /// Нажатие в тексте начинает протяжку.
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
    /// Каретка дотягивает выделение до крайней видимой строки.
    /// `false` — тянуть нечего: окно уже у края, каретки нет или это не протяжка.
    pub fn pointer_drag_overflow(
        &mut self,
        direction: isize,
        visible: usize,
        granularity: tn_core::edit::Granularity,
    ) -> bool {
        if !self.window.dragging {
            return false;
        }
        let visible = visible.max(1);
        let last = self.buffer.line_count().saturating_sub(1);
        let old = self.window.scroll();
        let next =
            tn_core::textwin::clamp_scroll(old, direction.signum(), self.max_scroll(visible));
        if next == old {
            return false;
        }
        self.window.set_scroll(next);
        let row = if direction < 0 {
            next
        } else {
            (next + visible - 1).min(last)
        };
        let width = self
            .buffer
            .line(row)
            .map(|line| line.chars().count())
            .unwrap_or(0);
        let col = self.buffer.cursor().1.min(width);
        self.buffer.pointer_drag(row, col, granularity);
        true
    }

    /// Сколько строк можно прокрутить: последняя строка остаётся на экране.
    fn max_scroll(&self, visible: usize) -> usize {
        self.buffer.line_count().saturating_sub(visible.max(1))
    }

    /// Видимые строки редактора: номер, текст, тон строки.
    ///
    /// Тон в правке — **только** про проверку: строка с ошибкой проверки помечается
    /// `Log(Error)`, остальные — `Plain`. Журнальный классификатор (`highlight::classify`) здесь
    /// не зовут: в файле кода или конфига строка `ERROR: …` — это текст программы, а не ошибка
    /// журнала (`F4-15`). В просмотре `classify` по-прежнему главный — там файл и правда лог.
    /// Строки окна правки — **как их видно**: при переносе строка ложится по ширине
    /// окна, при выключенном переносе сдвиг срезает её начало. Каретка стоит в координатах файла,
    /// поэтому окно рисует её по `col - hscroll` — модель об этом говорит `effective_hscroll`.
    pub fn rows(&self, visible: usize, wrap: bool, cols: usize) -> Vec<ViewerRow> {
        let visible = visible.max(1);
        let top = self.window.scroll().min(self.max_scroll(visible));
        let end = (top + visible).min(self.buffer.line_count());
        let error = self.error_line();
        let hscroll = self.effective_hscroll();
        (top..end)
            .flat_map(|index| {
                let text = self.buffer.line(index).unwrap_or("").to_string();
                let class = if error == Some(index + 1) {
                    tn_core::highlight::LineClass::Log(tn_core::highlight::LogLevel::Error)
                } else {
                    tn_core::highlight::LineClass::Plain
                };
                // Продолжение перенесённой строки номера не получает: это та же строка файла.
                if wrap {
                    tn_core::textwin::fold_limited(&text, cols, visible)
                        .into_iter()
                        .enumerate()
                        .map(|(part, text)| ViewerRow {
                            number: if part == 0 {
                                format!("{:>6}", index + 1)
                            } else {
                                String::new()
                            },
                            text,
                            class,
                            runs: Vec::new(),
                        })
                        .collect::<Vec<_>>()
                } else {
                    vec![ViewerRow {
                        number: format!("{:>6}", index + 1),
                        text: tn_core::textwin::shift(&text, hscroll),
                        class,
                        runs: Vec::new(),
                    }]
                }
            })
            .take(visible)
            .collect()
    }

    /// Сдвиг, который правка показывает: каретка не имеет права уехать за край. Пока она левее
    /// сдвига, окно стоит на ней — иначе человек правил бы текст, которого не видит.
    pub fn effective_hscroll(&self) -> usize {
        self.window.hscroll().min(self.cursor().1)
    }

    /// Самый широкий край: дальше сдвигать нечего.
    pub fn widest_line(&self) -> usize {
        (0..self.buffer.line_count())
            .filter_map(|index| self.buffer.line(index))
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0)
    }

    /// `Alt+←`/`Alt+→`: сдвиг окна правки по горизонтали.
    pub fn shift_horizontal(&mut self, delta: isize, limit: usize) -> bool {
        self.window.shift_horizontal(delta, limit)
    }

    /// Общее окно правки — для дверей, которые задают ширину и сдвиг со стороны модели.
    pub(crate) fn text_window_mut(&mut self) -> &mut TextWindow {
        &mut self.window
    }

    /// Верх окна, который редактор показывает: он же нужен вьюхе для каретки.
    pub fn window_top(&self, visible: usize) -> usize {
        self.window.scroll().min(self.max_scroll(visible))
    }

    /// Колесо мыши двигает окно, а каретку оставляет на месте — как в первой
    /// версии. Любая клавиша вернёт окно к каретке (`follow_cursor`).
    pub fn scroll_by(&mut self, delta: isize, visible: usize) {
        let count = self.buffer.line_count();
        self.window.scroll_by(delta, visible, count);
    }

    /// Запрос поиска, который помнит редактор: им же заполняется форма `Ctrl+F`.
    pub fn query(&self) -> &str {
        self.window.query()
    }

    /// Снять запрос, совпадения и текущую подсветку.
    pub fn clear_search(&mut self) {
        self.window.clear_search();
        self.matches_stale = false;
    }

    /// Найти `query` и встать на первое совпадение; возвращает их число.
    /// Поиск тот же, что в просмотре: без учёта регистра, по всем строкам. Каретка
    /// переезжает — иначе человек искал бы глазами то, что уже найдено.
    pub fn search(&mut self, query: &str, visible: usize) -> usize {
        self.window.set_query(query);
        let found = self.buffer.find_matches(self.window.query());
        self.window.replace_matches(found);
        self.matches_stale = false;
        match self.window.first_match() {
            Some((row, col)) => {
                self.window.current = Some(0);
                self.buffer.set_cursor(row, col);
                self.follow_cursor(visible);
            }
            None => self.window.current = None,
        }
        self.window.matches.len()
    }

    /// Следующее (`F3`, `delta = 1`) или предыдущее (`Shift+F3`) совпадение.
    /// `(строка, колонка, всего)` — с нуля, как в `cursor()`. Ход по кругу, как в просмотре:
    /// с последнего совпадения `n` возвращает к первому, а не упирается в конец.
    pub fn step_match(&mut self, delta: isize, visible: usize) -> Option<(usize, usize, usize)> {
        // Кэш списка — истина, пока текст не менялся: листать совпадения по
        // кругу (`F3` много раз подряд) не должно стоить полного скана буфера
        // на каждое нажатие. Правка ставит `matches_stale`, и первый шаг после
        // неё пересчитывает список ровно один раз; модель по-прежнему помнит
        // его, чтобы `state`, подсказка и окно считали по одному числу.
        if self.matches_stale {
            self.refresh_matches();
        }
        if self.window.matches.is_empty() {
            self.window.current = None;
            return None;
        }
        let total = self.window.matches.len();
        let cursor = self.buffer.cursor();
        let index = if delta >= 0 {
            self.window.matches
                .iter()
                .position(|(row, col)| (*row, *col) > cursor)
                .unwrap_or(0)
        } else {
            self.window.matches
                .iter()
                .rposition(|(row, col)| (*row, *col) < cursor)
                .unwrap_or(total - 1)
        };
        let (row, col) = self.window.matches[index];
        self.window.current = Some(index);
        self.buffer.set_cursor(row, col);
        self.follow_cursor(visible);
        Some((row, col, total))
    }

    /// Список совпадений по запросу окна и текущее — ближайшее к каретке.
    /// Так поиск переживает то, что текст пересобрали (смена кодировки, `F5`):
    /// «найдено 3/7» не пропадает из подсказки, а указывает на то, что под кареткой.
    fn refresh_matches(&mut self) {
        self.window.matches = self.buffer.find_matches(self.window.query());
        let cursor = self.buffer.cursor();
        self.window.current = if self.window.matches.is_empty() {
            None
        } else {
            Some(
                self.window.matches
                    .iter()
                    .position(|position| *position >= cursor)
                    .unwrap_or(self.window.matches.len() - 1),
            )
        };
        self.matches_stale = false;
    }

    /// Каретка всегда в поле зрения: окно подтягивается к ней, а не наоборот.
    fn follow_cursor(&mut self, visible: usize) {
        // Всё, что зависит от выделения и каретки, живёт при них: слово для футера и пара
        // скобок не пересчитываются в кадре и не считаются второй раз в окне.
        self.refresh_word_matches();
        self.refresh_bracket();
        let visible = visible.max(1);
        let cursor_row = self.buffer.cursor().0;
        let count = self.buffer.line_count();
        self.window.scroll_to_cursor(cursor_row, visible, count);
    }
}

/// Что сделала клавиша в окне правки.
/// `Continue` — обычный ход: `editor_press` доследит за кареткой и отметит правку.
/// `Return` — клавиша сама знает, чем кончилось (`F2`, `F5`, `Esc`), хвост ей не нужен.
enum EditorPress {
    Continue(Outcome),
    Return(Outcome),
}

impl Shell {
    /// `Ctrl+G`: переход к строке — только в правке, где есть каретка.
    pub fn open_goto_line(&mut self) -> Outcome {
        // Одна дверь на оба окна: где каретка, туда и переход. В просмотре
        // принимается ещё и смещение (`0x1A40`), если файл показан hex-дампом.
        if let Some(editor) = self.editor.as_ref() {
            let lines = editor.buffer().line_count();
            let _ = self.dialog_open(tn_core::dialog::Dialog::goto_line(lines));
            return Outcome::Done;
        }
        if let Some(viewer) = self.viewer.as_ref() {
            let lines = viewer.line_count();
            let _ = self.dialog_open(tn_core::dialog::Dialog::goto_line(lines));
            return Outcome::Done;
        }
        Outcome::Error("no-text-window".to_string())
    }

    /// `Ctrl+Shift+F`: замена по всему файлу — только в правке.
    ///
    /// Окно то же, но режим помнится: кто один раз сменил его на выражение, не должен
    /// каждый раз искать переключатель. Режим живёт в `state.editor.replace_regex` — там его
    /// видит и окно, и протокол.
    pub fn open_replace(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let find = editor.query().to_string();
        let dialog = if self.replace_regex_mode {
            tn_core::dialog::Dialog::replace_text_regex(&find, "")
        } else {
            tn_core::dialog::Dialog::replace_text(&find, "")
        };
        let _ = self.dialog_open(dialog);
        Outcome::Done
    }

    /// Переключить режим окна замены: `on` — выражение, `off` — подстрока.
    ///
    /// Отдельная дверь, а не поле в окне: у окна два поля и две кнопки, третий переключатель
    /// в нём был бы лишним, а режим переключают редко (и потому должны помнить).
    pub fn editor_replace_regex_mode(&mut self, arg: &str) -> Outcome {
        let on = match arg.trim() {
            "" | "toggle" => !self.replace_regex_mode,
            "on" | "да" => true,
            "off" | "нет" => false,
            other => return Outcome::Error(format!("regex-unknown: {other}")),
        };
        self.replace_regex_mode = on;
        Outcome::Done
    }

    /// Режим окна замены строкой — для `state` и двери без аргумента.
    pub fn editor_replace_regex_text(&self) -> &'static str {
        if self.replace_regex_mode { "on" } else { "off" }
    }

    /// Поиск в правке тем же правилом, что в просмотре (без учёта регистра).
    pub fn editor_search(&mut self, query: &str) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if query.is_empty() {
            editor.clear_search();
            return Outcome::Done;
        }
        if editor.search(query, visible) > 0 {
            Outcome::Done
        } else {
            Outcome::Error("no-match".to_string())
        }
    }

    /// `F3`/`Shift+F3` в правке: следующее/предыдущее совпадение прошлого поиска.
    pub fn editor_next_match(&mut self, delta: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        match editor.step_match(delta, visible) {
            Some(_) => Outcome::Done,
            None => Outcome::Error("no-match".to_string()),
        }
    }

    /// Замена всех вхождений в правке: одна запись отмены на пачку.
    pub fn editor_replace(&mut self, find: &str, replace: &str) -> Outcome {
        if find.is_empty() {
            return Outcome::Error("empty-query".to_string());
        }
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.buffer.replace_all(find, replace) == 0 {
            return Outcome::Error("no-match".to_string());
        }
        self.note_editor_change();
        // Замена меняет и HEX-цвета файла: полосу палитры обновляем сразу.
        self.refresh_editor_colors();
        Outcome::Done
    }

    /// Замена по регулярному выражению в правке: **сначала число**, потом применение.
    ///
    /// Порядок здесь не украшение, а обещание, которое дала карточка: человек видит, сколько
    /// замен будет, и только потом соглашается. Считает и заменяет один и тот же обход
    /// (`count_regex`/`replace_all_regex`), поэтому показанное и сделанное не расходятся.
    ///
    /// `dry_run = true` — только посчитать и сказать числом: так отвечает дверь без применения
    /// и так предпросмотр спрашивает «сколько?», не трогая файл.
    pub fn editor_replace_regex(
        &mut self,
        pattern: &str,
        template: &str,
        dry_run: bool,
    ) -> Outcome {
        if pattern.is_empty() {
            return Outcome::Error("empty-query".to_string());
        }
        // Битое выражение — ответ словами, а не «нет совпадений»: человек правит шаблон, а не ищет
        // ошибку в файле.
        let compiled = match tn_core::pattern::Pattern::parse(pattern, true) {
            Ok(tn_core::pattern::Pattern::Regex(compiled)) => compiled,
            Ok(_) => return Outcome::Error("regex-expected".to_string()),
            Err(error) => return Outcome::Error(error.to_string()),
        };
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let count = editor.buffer.count_regex(&compiled);
        if count == 0 {
            return Outcome::Error("no-match".to_string());
        }
        if dry_run {
            // Ничего не меняли: ответ — число. Дверь напечатает его как `replaced: 0, would: N`.
            return Outcome::Done;
        }
        if editor.buffer.replace_all_regex(&compiled, template) == 0 {
            return Outcome::Error("no-match".to_string());
        }
        self.note_editor_change();
        self.refresh_editor_colors();
        Outcome::Done
    }

    /// Сколько замен сделает выражение — **без правки**. `None` — выражения нет или оно битое.
    ///
    /// Нужно трём местам: предпросмотру перед подтверждением, двери `edit replace-regex` без
    /// применения и строке состояния. Один счёт на всех — чтобы «показали 5» и «заменили 7»
    /// не могли разойтись.
    pub fn editor_regex_count(&self, pattern: &str) -> Option<usize> {
        let compiled = match tn_core::pattern::Pattern::parse(pattern, true) {
            Ok(tn_core::pattern::Pattern::Regex(compiled)) => compiled,
            _ => return None,
        };
        self.editor
            .as_ref()
            .map(|editor| editor.buffer.count_regex(&compiled))
    }

    /// Открыть редактор на файле под курсором.
    pub fn open_edit(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Dir || entry.kind() == EntryKind::Parent {
            return Outcome::Error(format!("is-a-directory: {}", entry.path().display()));
        }
        self.open_edit_path_background(entry.path())
    }

    /// Открыть редактор на конкретном файле.
    /// С несохранёнными изменениями — сначала вопрос: буфер не выбрасывается молча, путь ждёт
    /// ответа в `pending_open` (аудит 93, находка A). Тот же грязный файл не перечитывается.
    /// Синхронная дверь совместимости для вызовов модели вне UI. F4 и диалоговые двери используют
    /// `open_edit_path_background`, чтобы чтение не занимало обработчик кадра.
    pub fn open_edit_path(&mut self, path: &Path) -> Outcome {
        if let Some(outcome) =
            self.guard_dirty_editor(path, EditorIntent::Open(path.to_path_buf()))
        {
            return outcome;
        }
        self.open_edit_path_sync_now(path)
    }

    /// F4/UI-вариант: сначала разрешить dirty-буфер, затем enqueue чтение; прежнее окно остаётся
    /// на месте до доставки актуального worker-ответа.
    pub fn open_edit_path_background(&mut self, path: &Path) -> Outcome {
        if let Some(outcome) =
            self.guard_dirty_editor(path, EditorIntent::OpenBackground(path.to_path_buf()))
        {
            return outcome;
        }
        self.open_edit_path_now(path)
    }

    /// Страж грязного буфера на входе обеих дверей открытия правки: тот же файл не
    /// перечитывается, другой грязный буфер спрашивает человека (`intent` — что сделать
    /// по «да»), чистый путь возвращает `None` — дальше решает уже сама дверь.
    fn guard_dirty_editor(&mut self, path: &Path, intent: EditorIntent) -> Option<Outcome> {
        self.invalidate_pending_editor_open();
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.is_dirty() && editor.path() == path)
        {
            return Some(Outcome::Done);
        }
        let dirty_other = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.is_dirty() && editor.path() != path);
        if dirty_other {
            self.editor_intent = Some(intent);
            let question = tn_core::dialog::Dialog::editor_open_other(&self.editor_file_name());
            return Some(self.dialog_open(question));
        }
        None
    }

    /// Устаревший/отменённый запрос не должен заменять редактор, открытый позже.
    pub(crate) fn invalidate_pending_editor_open(&mut self) {
        if let Some(pending) = self.pending_editor_open.take() {
            let _ = self.jobs.cancel(pending.job_id);
        }
    }

    pub fn is_pending_editor_open_job(&self, id: u64) -> bool {
        self.pending_editor_open
            .as_ref()
            .is_some_and(|pending| pending.job_id == id)
    }

    /// Headless-вызов ждёт именно свой F4 worker-result; UI получает `Queued` и продолжает кадры.
    pub fn wait_editor_open_job(&mut self, id: u64, timeout: std::time::Duration) -> Outcome {
        if !self.is_pending_editor_open_job(id) {
            return Outcome::Error(format!("no-such-editor-open-job: {id}"));
        }
        let start = Instant::now();
        loop {
            while let Some(finished) = self.jobs.poll_one() {
                let target = finished.id == id;
                let outcome = self.take_job_result(finished);
                if let Some(outcome) = outcome {
                    if target {
                        return outcome;
                    }
                    self.last_job = Some(outcome);
                }
            }
            if !self.is_pending_editor_open_job(id) {
                return self.last_job.take().unwrap_or(Outcome::Done);
            }
            if start.elapsed() >= timeout {
                self.invalidate_pending_editor_open();
                return Outcome::Error("timeout".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Открыть, уже получив ответ на dirty-buffer: чтение — в worker.
    pub(super) fn open_edit_path_now(&mut self, path: &Path) -> Outcome {
        self.editor_intent = None;
        self.invalidate_pending_editor_open();
        let Some(request_id) = self.next_editor_request_id.checked_add(1) else {
            return Outcome::Error("editor-request-id-exhausted".to_string());
        };
        self.next_editor_request_id = request_id;
        let previous_editor = self
            .editor
            .as_ref()
            .map(|editor| (editor.path().to_path_buf(), editor.buffer().revision()));
        let editor_generation = self.editor_generation;
        let job_id = self.jobs.enqueue_report(
            "editor-open",
            vec![path.to_path_buf()],
            jobs::ReportWork::EditorOpen { request_id },
        );
        self.pending_editor_open = Some(PendingEditorOpen {
            job_id,
            request_id,
            path: path.to_path_buf(),
            previous_editor,
            editor_generation,
        });
        Outcome::Queued(job_id)
    }

    /// Прямой синхронный совместимый путь для тестов/не-UI клиентов.
    pub(super) fn open_edit_path_sync_now(&mut self, path: &Path) -> Outcome {
        self.editor_intent = None;
        self.invalidate_pending_editor_open();
        match tn_fs::read_text_file(path, EDIT_LIMIT) {
            Ok(file) => {
                let readonly = file.truncated
                    || tn_fs::attributes::read(path)
                        .map(|attributes| attributes.readonly)
                        .unwrap_or(false);
                self.install_editor_file(path, &file, readonly);
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(error.wire())
            }
        }
    }

    pub(crate) fn apply_editor_read(&mut self, done: jobs::EditorReadDone) -> Outcome {
        self.install_editor_file(&done.path, &done.file, done.readonly);
        Outcome::Done
    }

    fn install_editor_file(
        &mut self,
        path: &Path,
        file: &tn_fs::textfile::TextFile,
        readonly: bool,
    ) {
        self.editor_generation = self.editor_generation.wrapping_add(1);
        self.set_text_focus(Some(tn_core::winmenu::WindowKind::Editor));
        self.text_rows[tn_core::winmenu::WindowKind::Editor.index()] = None;
        let mut window = TextWindow::new(
            path.to_path_buf(),
            file.encoding,
            file.line_ending,
            file.truncated,
        );
        window.set_line_info(file.mixed, file.eols.clone());
        self.editor = Some(Editor::from_file(window, file, None, readonly));
        self.refresh_editor_check();
        self.refresh_editor_colors();
    }

    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    /// Заголовок редактора: путь, кодировка, концы строк, курсор, «изменён».
    pub fn editor_title(&self) -> Option<String> {
        // Шапка — из общего снимка обоих окон, а не из своей арифметики (`F4-19`).
        Some(
            self.text_header(tn_core::winmenu::WindowKind::Editor)?
                .title(),
        )
    }

    pub fn editor_rows(&self) -> Vec<ViewerRow> {
        match self.editor.as_ref() {
            Some(editor) => {
                let mut rows = editor.rows(
                    self.text_rows_count(tn_core::winmenu::WindowKind::Editor),
                    self.text_wrap,
                    self.text_cols_count(tn_core::winmenu::WindowKind::Editor),
                );
                // Невидимые символы — из модели, а не из окна: те же строки рисуют TUI и GPUI.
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

    /// `F8` в правке: каретка на строку ошибки проверки JSON/TOML, `Shift+F8` — назад, где
    /// стояла. В просмотре `F8` листает ошибки журнала, а в правке журнальных строк не бывает,
    /// зато есть проверка — к её ошибке человек и хочет попасть. Один шаг туда и обратно:
    /// второй `F8` на той же строке ничего не делает.
    pub fn editor_goto_problem(&mut self, delta: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if delta < 0 {
            let Some((row, col)) = editor.problem_return.take() else {
                return Outcome::Error("no-problem-return".to_string());
            };
            editor.buffer.set_cursor(row, col);
            editor.follow_cursor(visible);
            return Outcome::Done;
        }
        let Some(line) = editor.error_line() else {
            return Outcome::Error("no-problem-in-file".to_string());
        };
        let (row, col) = editor.buffer.cursor();
        if row + 1 == line {
            // Уже на строке ошибки: возвращать туда же некуда.
            return Outcome::Done;
        }
        editor.problem_return = Some((row, col));
        editor.buffer.set_cursor(line - 1, 0);
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// Файл открытого редактора изменили снаружи (после чтения или записи).
    pub fn editor_external_change(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.external_change)
    }

    /// Сравнить отпечаток файла редактора с тем, что был при чтении: `true` — снаружи
    /// изменилось. Отдельным методом, чтобы тест спрашивал без часов и без кадров.
    pub fn watch_editor_now(&mut self) -> bool {
        // Правило одно на оба окна: метка не та и её не принимали кнопкой.
        self.watch_text_now(tn_core::winmenu::WindowKind::Editor)
    }

    /// Тот же опрос, но не чаще `WATCH_EVERY`: его двигает кадр.
    pub fn poll_editor_watch(&mut self) -> bool {
        self.poll_text_watch(tn_core::winmenu::WindowKind::Editor)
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
    ///
    /// Считается не всегда: `#` в буфере — единственный повод. Без него цветов нет
    /// (и `colors` пуст), а `buffer.text()` на файле 1.4 МБ стоит 0.6 мс плюс скан
    /// 0.9 мс — это цена на **каждую** букву (аудит, проход 2). Проверка строк
    /// (`contains('#')`) не собирает текст заново и стоит на два порядка дешевле.
    pub fn refresh_editor_colors(&mut self) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if !editor.buffer.lines().iter().any(|line| line.contains('#')) {
            editor.colors.clear();
            return;
        }
        editor.colors = tn_core::color::scan_hex_colors(&editor.buffer.text());
    }

    /// Палитра: выбран цвет номером — диалог замены всех его вхождений.
    pub fn editor_pick_color(&mut self, index: usize) -> Outcome {
        let Some(color) = self
            .editor_colors()
            .get(index)
            .map(|color| color.hex.clone())
        else {
            return Outcome::Error("no-such-color".to_string());
        };
        self.with_dialog_owner(
            DialogOwner::Window(tn_core::winmenu::WindowKind::Editor),
            |this| this.dialog_open(tn_core::dialog::Dialog::color_replace(&color)),
        )
    }

    /// Заменить цвет во всём файле (диалог палитры). Возвращает число замен.
    pub fn editor_replace_color(&mut self, old_hex: &str, new_hex: &str) -> Outcome {
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let new_hex = new_hex.trim();
        // Проверяем вход до диска и до буфера: «не HEX» — это ответ, а не тишина.
        let Some(canonical) = tn_core::color::canonical_hex(new_hex.trim_start_matches('#')) else {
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
    /// Файл больше `CHECK_LIMIT` не разбирается: `TooLarge` — честный ответ «не проверял», а не
    /// молчание. Это и есть «проверка в фоне»: модель остаётся детерминированной (протокол
    /// обязан быть повторяемым), а тяжёлый разбор в поток интерфейса не попадает вовсе.
    pub fn refresh_editor_check(&mut self) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let status = match tn_core::check::CheckKind::for_path(editor.window.path()) {
            None => tn_core::check::CheckStatus::Unsupported,
            Some(kind) if editor.buffer.byte_len() > CHECK_LIMIT => {
                tn_core::check::CheckStatus::TooLarge(kind)
            }
            Some(_) => {
                tn_core::check::validate_for_path(editor.window.path(), &editor.buffer.text())
                    .unwrap_or(tn_core::check::CheckStatus::Unsupported)
            }
        };
        editor.check = status;
        editor.check_pending = false;
        editor.last_check = Instant::now();
    }

    /// Текст изменился: мелкий файл проверяем сразу, крупный — на ближайшем кадре,
    /// слишком крупный — не проверяем совсем.
    fn note_editor_change(&mut self) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let len = editor.buffer.byte_len();
        let kind = tn_core::check::CheckKind::for_path(editor.window.path());
        // Любая правка проходит здесь (печать, клавиши, замены, вставка, отмена):
        // совпадения поиска после неё устарели. Сразу не пересчитываем — в большом
        // файле с активным запросом это был бы скан на каждую букву; `step_match`
        // обновит кэш один раз перед следующим шагом.
        if let Some(editor) = self.editor.as_mut() {
            editor.matches_stale = true;
        }
        match kind {
            Some(kind) if len > CHECK_LIMIT => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.check = tn_core::check::CheckStatus::TooLarge(kind);
                    editor.check_pending = false;
                }
            }
            Some(_) if len > CHECK_NOW_LIMIT => {
                // «Проверяю…» видно сразу, а разбор — на кадре: человек не ждёт
                // мегабайт на каждую букву.
                if let Some(editor) = self.editor.as_mut() {
                    editor.check = editor.check.checking();
                    editor.check_pending = true;
                }
            }
            _ => self.refresh_editor_check(),
        }
        self.refresh_editor_colors();
    }

    /// Верх окна редактора — вьюхе он нужен для каретки.
    pub fn editor_window_top(&self) -> usize {
        match self.editor.as_ref() {
            Some(editor) => {
                editor.window_top(self.text_rows_count(tn_core::winmenu::WindowKind::Editor))
            }
            None => 0,
        }
    }

    /// Колесо в окне правки: листает окно, каретка стоит. Одна дверь для окна и протокола
    /// (`editor scroll up|down`): считать строки по высоте главного окна здесь нельзя.
    pub fn editor_scroll(&mut self, delta: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.scroll_by(delta, visible);
        Outcome::Done
    }

    /// Положение ползунка: окно движется, каретка остаётся на месте.
    pub fn editor_scroll_fraction(&mut self, fraction: f64) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let Some(top) =
            tn_core::textwin::scroll_for_fraction(editor.buffer.line_count(), visible, fraction)
        else {
            return Outcome::Error("invalid-scroll-fraction".to_string());
        };
        editor.window.set_scroll(top);
        Outcome::Done
    }

    /// Клик мышью в тексте: каретка на строку и колонку (обе с нуля).
    /// Колонку окно считает по ширине моноширинного знака, модель подрезает
    /// её по длине строки — так клик за концом строки ставит каретку в конец.
    pub fn editor_set_cursor(&mut self, row: usize, col: usize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.buffer.set_cursor(row, col);
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// Клик мышью с числом кликов из события окна: `1` — каретка и якорь под курсором,
    /// `2` — слово под ним, `3` — логическая строка целиком. Разряд запоминается: протяжка
    /// после двойного клика растёт по словам, после тройного — по строкам.
    pub fn editor_pointer_click(&mut self, row: usize, col: usize, clicks: usize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        self.text_granularity = tn_core::edit::Granularity::from_clicks(clicks);
        let granularity = self.text_granularity;
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        // Якорь ставится заново, а не берётся от прошлого выделения: иначе второй
        // клик после протяжки тянул бы выделение от старой точки.
        editor.buffer.pointer_down(row, col, granularity);
        // Клик — начало протяжки: автопрокрутка за краем опирается на это состояние.
        editor.begin_drag();
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// Протяжка мышью: каретка идёт за курсором, якорь остаётся на месте нажатия.
    /// Та же пара, что у `Shift+стрелок`, — выделение одно на клавиши и на мышь.
    /// Разряд берётся от последнего нажатия: после двойного клика тянем по словам.
    pub fn editor_pointer_drag(&mut self, row: usize, col: usize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let granularity = self.text_granularity;
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.buffer.pointer_drag(row, col, granularity);
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// Слово под выделением и его вхождения — футеру и `state`.
    pub fn editor_word(&self) -> Option<(String, Vec<(usize, usize)>)> {
        let editor = self.editor.as_ref()?;
        let word = editor.selected_word()?.to_string();
        Some((word, editor.word_matches().to_vec()))
    }

    /// Строки для рисок на треке правки: совпадения поиска без повторов.
    pub fn editor_track_lines(&self) -> Vec<usize> {
        self.editor
            .as_ref()
            .map(|editor| editor.track_lines())
            .unwrap_or_default()
    }

    /// Уровни вложенности видимых строк — направляющие отступов в поле текста.
    pub fn editor_indent_levels(&self) -> Vec<usize> {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        self.editor
            .as_ref()
            .map(|editor| editor.indent_levels(visible))
            .unwrap_or_default()
    }

    /// Пара скобок под кареткой — для подсветки в окне.
    pub fn editor_bracket_pair(&self) -> Option<((usize, usize), (usize, usize))> {
        self.editor.as_ref()?.bracket_pair()
    }

    /// Протяжка ушла за край окна правки: прокрутить и дотянуть выделение.
    pub fn editor_auto_scroll(&mut self, direction: isize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let granularity = self.text_granularity;
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if !editor.dragging() {
            return Outcome::Error("not-dragging".to_string());
        }
        if !editor.pointer_drag_overflow(direction, visible, granularity) {
            return Outcome::Error("no-scroll".to_string());
        }
        Outcome::Done
    }

    /// `F2`: записать файл той же кодировкой и теми же концами строк. Если файл изменили
    /// снаружи, запись не проходит: молча затереть чужую правку хуже, чем сказать о ней
    /// (`FS-SAFETY.md` §2).
    pub fn editor_save(&mut self) -> Outcome {
        if self.editor.as_ref().is_some_and(|editor| editor.unnamed) {
            return self.open_editor_save_as();
        }
        // Файл правили снаружи — спрашиваем, а не отвечаем кодом в пустоту:
        // человек уже нажал `F2` и ждёт записи, а решает пусть он.
        if !self.editor_read_only() && self.editor_external_change() {
            let question = Dialog::editor_overwrite(&self.editor_file_name());
            return self.dialog_open(question);
        }
        // Смешанные концы строк: записать «как было» можно, но человек должен знать,
        // что именно останется в файле (`F4-17`). Спрашиваем только у записи в тот же
        // файл — «Сохранить как…» пишет буфер как есть.
        let mixed = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.window.mixed() && !editor.window.truncated());
        if mixed && !self.editor_read_only() {
            let question = Dialog::editor_mixed_eol(&self.editor_file_name());
            return self.dialog_open(question);
        }
        self.save_editor_with(false, false)
    }

    /// «Оставить как было»: запись теми же концами строк, что были в файле, по строкам.
    /// Смешанный файл остаётся смешанным; повторный вопрос не показывается.
    pub fn editor_save_as_was(&mut self) -> Outcome {
        self.save_editor_with(false, true)
    }

    /// «Привести к LF»: концы строк окна меняются на `LF`, затем обычная запись. Чужую правку
    /// по-прежнему сверяем — режим вопроса про концы строк этой сверки не отменяет.
    pub fn editor_save_as_lf(&mut self) -> Outcome {
        if let Outcome::Error(code) = self.editor_set_line_ending("LF") {
            return Outcome::Error(code);
        }
        self.save_editor_with(false, false)
    }

    /// «Сохранить как…» — диалог с путём нового файла, открытым с текущего.
    pub fn open_editor_save_as(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        self.dialog_open(Dialog::save_editor_as(editor.window.path()))
    }

    /// Записать буфер под новым именем: та же кодировка и те же концы строк, что в окне.
    /// Существующий файл не затирается, исходный остаётся на месте, а окно переезжает на
    /// новый путь вместе с метками — иначе первая же `F2` писала бы в старый файл (`F4-17`).
    pub fn editor_save_as(&mut self, target: &Path) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if target.as_os_str().is_empty() {
            return Outcome::Error("bad-path: empty".to_string());
        }
        // Усечённый файл — только начало: сохранять его копию под новым именем значило бы
        // выдать половину файла за целый. Человек может смотреть и копировать, но не писать.
        if editor.window.truncated() {
            return Outcome::Error(
                "truncated-file: saving a partial buffer is disabled".to_string(),
            );
        }
        if target.exists() {
            return Outcome::Error(
                tn_fs::FsError::AlreadyExists {
                    path: target.to_path_buf(),
                }
                .wire(),
            );
        }
        let text = editor.buffer.text();
        let encoding = editor.window.encoding();
        let line_ending = editor.window.line_ending();
        // Копия смешанного файла остаётся смешанной: обычная `F2` для такого файла спрашивает,
        // а «Сохранить как…» приводила копию к одному стилю молча — то есть байты копии
        // отличались от байтов исходника.
        let keeping = editor.window.mixed();
        let eols = editor.window.eols().to_vec();
        // «Сохранить как…» создаёт файл, а не заменяет: занятое имя решает публикация, а не
        // `exists()` выше — между ними файл может появиться, и `expected = None` стёр бы его
        let attempt = if keeping {
            tn_fs::write_text_file_new_keeping_eols(target, &text, encoding, &eols, line_ending)
        } else {
            tn_fs::write_text_file_new(target, &text, encoding, line_ending)
        };
        let written = match attempt {
            Ok(written) => written,
            Err(error) => {
                self.stats.errors += 1;
                return Outcome::Error(error.wire());
            }
        };
        // Окно теперь смотрит на новый файл: путь, метки, свёртка и «изменён ли».
        editor.window.set_path(target.to_path_buf());
        // Признак смешанности берётся у записанного файла, а не снимается: копия может быть
        // смешанной так же, как исходник.
        editor
            .window
            .set_line_info(written.mixed, written.eols.clone());
        editor.note_written(written.stamp, &written.bytes);
        editor.unnamed = false;
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        if let Some(editor) = self.editor.as_mut() {
            editor.follow_cursor(visible);
        }
        // Новый файл — новый сосед в каталоге: панели перечитываются, как после любой записи.
        self.refresh_both();
        self.refresh_editor_check();
        self.refresh_editor_colors();
        if let Some(dialog) = save_warning_dialog(&written.warnings, true) {
            return self.dialog_open(dialog);
        }
        Outcome::Done
    }

    /// Имя файла в правке — для заголовка вопроса и `editor title`.
    pub fn editor_file_name(&self) -> String {
        self.editor
            .as_ref()
            .and_then(|editor| editor.path().file_name())
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// Сознательная перезапись (`OverwriteEditor`): человек увидел баннер
    /// «файл изменён снаружи» и решил, что его правка важнее чужой.
    pub fn editor_overwrite(&mut self) -> Outcome {
        self.save_editor_with(true, true)
    }

    /// `keep_eols` — запись «как было»: концы строк берутся по строкам файла, и смешанный
    /// файл остаётся смешанным. Иначе пишется один стиль окна (`F4-17`).
    fn save_editor_with(&mut self, force: bool, keep_eols: bool) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        // Усечённый файл называется своим кодом: «только начало» — точнее, чем «только чтение»,
        // и человек видит, почему запись не идёт.
        if editor.window.truncated() {
            return Outcome::Error(
                "truncated-file: saving a partial buffer is disabled".to_string(),
            );
        }
        if editor.readonly {
            return Outcome::Error("read-only".to_string());
        }
        // Сверка идёт перед резервированием и повторно после него; эти операции не атомарны
        // с изменением имён, поэтому при позднем конфликте нужны пути для ручной проверки.
        // Метки мало (та же длина и та же секунда не значат тот же файл) — в запись уходит свёртка.
        let expected = if force {
            None
        } else {
            Some(editor.content_hash)
        };
        let result = if keep_eols {
            tn_fs::write_text_file_keeping_eols(
                editor.window.path(),
                &editor.buffer.text(),
                editor.window.encoding(),
                editor.window.eols(),
                editor.window.line_ending(),
                expected,
            )
        } else {
            tn_fs::write_text_file_checked(
                editor.window.path(),
                &editor.buffer.text(),
                editor.window.encoding(),
                editor.window.line_ending(),
                expected,
            )
        };
        match result {
            Ok(written) => {
                editor.note_written(written.stamp, &written.bytes);
                editor.follow_cursor(visible);
                // В файле теперь ровно те концы строк, что легли при записи: окно берёт их
                // себе, поэтому следующий `F2` не спрашивает о том, о чём уже ответили.
                editor
                    .window
                    .set_line_info(written.mixed, written.eols.clone());
                // Панель обязана увидеть новый размер: перечитываем каталог.
                self.refresh_both();
                // Запись — тоже повод проверить: файл мог быть поправлен целиком.
                self.refresh_editor_check();
                if let Some(dialog) = save_warning_dialog(&written.warnings, true) {
                    return self.dialog_open(dialog);
                }
                Outcome::Done
            }
            // Чужую правку не затираем молча — даже если баннер ещё не успел
            // появиться: вопрос задаётся по факту отказа записи, а не по
            // показанному предупреждению. `force` сюда не попадает.
            Err(error) if error.code() == "changed-on-disk" && !force => {
                let question = editor_overwrite_question(&self.editor_file_name(), &error);
                self.dialog_open(question)
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    /// `Esc`: с изменениями — вопрос «Сохранить?», а не отказ `error: unsaved`.
    /// Код без подсказки человек читал как «программа просто не даёт»; теперь три кнопки
    /// (сохранить / не сохранять / отмена), ответ обрабатывает `apply_confirm`. Чистый буфер
    /// закрывается без вопроса.
    pub fn editor_close(&mut self) -> Outcome {
        self.invalidate_pending_editor_open();
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        // Закрытие — это закрытие, а не «открыть отложенный файл». Намерение помнится: ответ
        // «Сохранить» может потянуть второй вопрос, и вернуться к закрытию будет из чего.
        self.editor_intent = Some(EditorIntent::Close);
        if editor.is_dirty() {
            let question = Dialog::editor_save(&self.editor_file_name());
            return self.with_dialog_owner(
                DialogOwner::Window(tn_core::winmenu::WindowKind::Editor),
                |this| this.dialog_open(question),
            );
        }
        self.editor_intent = None;
        self.close_editor_now()
    }

    /// Закрыть правку, не спрашивая: буфер либо чист, либо человек уже ответил.
    pub fn close_editor_now(&mut self) -> Outcome {
        self.invalidate_pending_editor_open();
        if self.editor.is_none() {
            return Outcome::Error("no-editor".to_string());
        }
        self.editor = None;
        self.editor_generation = self.editor_generation.wrapping_add(1);
        self.text_rows[tn_core::winmenu::WindowKind::Editor.index()] = None;
        let _ = self.window_menu_close(tn_core::winmenu::WindowKind::Editor);
        // Фокус уходит просмотру, если он открыт: клавиша не должна пропадать в пустоту.
        self.set_text_focus(
            self.viewer
                .is_some()
                .then_some(tn_core::winmenu::WindowKind::Viewer),
        );
        Outcome::Done
    }

    /// `Ctrl+C`: выделенное — в системный буфер. Без выделения — `nothing-selected`, а не
    /// «копировать строку»: в буфер не должно уходить то, чего не выделяли. В режиме «только чтение» копировать можно: смотреть не запрещено.
    pub fn editor_copy(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        let Some(text) = editor.buffer.selected_text() else {
            return Outcome::Error("nothing-selected".to_string());
        };
        match self.system_clipboard.set_text(&text) {
            Ok(()) => {
                self.last_clipboard = Some(text);
                Outcome::Done
            }
            Err(code) => Outcome::Error(code),
        }
    }

    /// `Ctrl+X`: выделенное в буфер и из текста. Порядок важен: сперва буфер, потом текст —
    /// если буфер отказал (`no-clipboard` на машине без сессии), вырезанное остаётся на месте,
    /// а не исчезает в никуда.
    pub fn editor_cut(&mut self) -> Outcome {
        if self.editor_read_only() {
            return Outcome::Error("read-only".to_string());
        }
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        let Some(text) = editor.buffer.selected_text() else {
            return Outcome::Error("nothing-selected".to_string());
        };
        match self.system_clipboard.set_text(&text) {
            Ok(()) => self.last_clipboard = Some(text),
            Err(code) => return Outcome::Error(code),
        }
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        if let Some(editor) = self.editor.as_mut() {
            editor.buffer.delete_selection();
            editor.check_pending = true;
            editor.follow_cursor(visible);
        }
        self.note_editor_change();
        Outcome::Done
    }

    /// `Ctrl+V`: текст из буфера в каретку (выделение заменяется). Пустой буфер —
    /// `clipboard-empty`: тихая вставка пустоты выглядела бы как «ничего не произошло».
    pub fn editor_paste(&mut self) -> Outcome {
        if self.editor_read_only() {
            return Outcome::Error("read-only".to_string());
        }
        if self.editor.is_none() {
            return Outcome::Error("no-editor".to_string());
        }
        match self.system_clipboard.get_text() {
            Ok(text) if text.is_empty() => Outcome::Error("clipboard-empty".to_string()),
            Ok(text) => self.editor_type(&text),
            Err(code) => Outcome::Error(code),
        }
    }

    /// `Ctrl+A` в правке — выделить весь текст (а не отметить всё в панели).
    pub fn editor_select_all(&mut self) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        editor.buffer.select_all();
        editor.follow_cursor(visible);
        Outcome::Done
    }

    /// Выделение правки упорядоченной парой — для окна и для `state`.
    pub fn editor_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        self.editor
            .as_ref()
            .and_then(|editor| editor.buffer.selection())
    }

    /// Снять выделение: `Esc` в правке сначала снимает его, а закрывает — вторым.
    pub fn editor_clear_selection(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if !editor.buffer.has_selection() {
            return Outcome::Error("nothing-selected".to_string());
        }
        editor.buffer.clear_selection();
        Outcome::Done
    }

    /// Режим «только чтение» этого окна.
    pub fn editor_read_only(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| editor.readonly)
    }

    /// Можно ли писать в буфер: одна дверь на все правящие вызовы и один код отказа
    /// (`read-only`). Раньше половина отвечала `readonly`, а `edit type` и `editor transform`
    /// флаг не спрашивали вовсе — «только чтение» становилось изменённым (находка C).
    fn editor_write_denied(&self) -> Option<Outcome> {
        // Усечённый файл — только начало: писать его нельзя, даже если флаг
        // «только чтение» человек снял. Код тот же, что у флага: `read-only`.
        let truncated = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.window.truncated());
        if truncated || self.editor_read_only() {
            Some(Outcome::Error("read-only".to_string()))
        } else {
            None
        }
    }

    /// Клавиши окна правки, которые меняют текст: в «только чтение» они
    /// отвечают отказом, а движение, выделение, копирование и прокрутка — нет.
    fn editor_press_writes(text: &str) -> bool {
        matches!(
            text,
            "enter"
                | "backspace"
                | "delete"
                | "ctrl-backspace"
                | "ctrl-delete"
                | "ctrl-d"
                | "ctrl-shift-k"
                | "alt-up"
                | "alt-down"
                | "tab"
                | "shift-tab"
                | "ctrl-z"
                | "ctrl-y"
        )
    }

    /// Переключатель «только чтение»: правки и смена концов строк запрещены,
    /// перечитывание с диска — разрешено.
    pub fn editor_toggle_read_only(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        // Снять «только чтение» у усечённого файла нельзя: правка ушла бы в начало,
        // а хвост потерялся бы молча. Код говорит, почему именно.
        if editor.readonly && editor.window.truncated() {
            return Outcome::Error("truncated-file: only the beginning is loaded".to_string());
        }
        editor.readonly = !editor.readonly;
        Outcome::Done
    }

    /// Явная установка режима: так окно и протокол не зависят от текущего флага.
    pub fn editor_set_read_only(&mut self, read_only: bool) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        if !read_only && editor.window.truncated() {
            return Outcome::Error("truncated-file: only the beginning is loaded".to_string());
        }
        editor.readonly = read_only;
        Outcome::Done
    }

    /// Смена кодировки открытого файла — только на чистом буфере: после правки текст уже не те
    /// байты на диске, и «перекодировать» его значило бы выдумать содержимое. Байты берём из
    /// кэша чтения, а если он освобождён — перечитываем файл, но лишь пока он не изменён снаружи.
    /// `auto` — такой же выбор, как кодовая страница: человек отменяет свою страницу и возвращает
    /// автоопределитель (`view encoding auto`), а не ставит `UTF-8` руками.
    pub fn editor_set_encoding(&mut self, label: &str) -> Outcome {
        let Some(choice) = super::viewer::parse_encoding_choice(label) else {
            return Outcome::Error(format!("unknown-encoding: {label}"));
        };
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.window.truncated() {
            return Outcome::Error("truncated-file".to_string());
        }
        if editor.encoding_choice == choice {
            return Outcome::Done;
        }
        if editor.is_dirty() {
            return Outcome::Error("encoding-locked: save or reload first".to_string());
        }
        let stamp = editor.stamp;
        let path = editor.window.path().to_path_buf();
        let bytes = if editor.unnamed {
            Vec::new()
        } else if editor.bytes.is_empty() {
            match tn_fs::read_text_file(&path, EDIT_LIMIT) {
                Ok(file) if file.stamp == stamp => file.bytes,
                Ok(_) => return Outcome::Error("changed-on-disk".to_string()),
                Err(error) => return Outcome::Error(error.wire()),
            }
        } else {
            editor.bytes.clone()
        };
        // Авто — это «спросить определитель», а не «оставить прежнюю страницу».
        let target = choice.unwrap_or_else(|| tn_fs::detect_encoding(&bytes));
        // Строго: мягкий разбор превратил бы невалидные байты в `U+FFFD`, и первая же запись
        // положила бы на диск другие байты.
        let text = match tn_fs::decode_file_bytes_strict(&bytes, target) {
            Ok(text) => text,
            Err(error) => {
                self.stats.errors += 1;
                return Outcome::Error(error.wire());
            }
        };
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        if let Some(editor) = self.editor.as_mut() {
            let cursor = editor.buffer.cursor();
            editor.buffer = tn_core::edit::Buffer::from_text(&text);
            // Тот же файл в другой кодировке — каретка стоит там же, где стояла: смена
            // кодировки не должна выбрасывать человека в начало файла (`Ctrl+E` в Lister).
            editor.buffer.set_cursor(cursor.0, cursor.1);
            editor.window.set_encoding(target);
            editor.encoding_choice = choice;
            // Список совпадений считается по новому тексту: буфер заменён целиком,
            // а «найдено 3/7» в подсказке остаётся правдой.
            editor.refresh_matches();
            editor.bytes = bytes;
            editor.external_change = false;
            editor.follow_cursor(visible);
        }
        self.refresh_editor_check();
        self.refresh_editor_colors();
        Outcome::Done
    }

    /// Следующая кодировка по кругу: компактная замена выпадающему списку первой версии,
    /// где окно не рисует собственный дропдаун. После последней страницы — **авто**, как
    /// у просмотра: `Ctrl+E` по кругу возвращает определитель, а не `UTF-8`.
    pub fn editor_cycle_encoding(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        let all = tn_fs::TextEncoding::ALL;
        // Точка отсчёта — выбор человека, а если его нет, то метка в шапке: смена
        // кодировки без видимой смены («авто» → тот же `UTF-8`) выглядела бы поломкой.
        let index = match editor.encoding_choice {
            Some(current) => all.iter().position(|encoding| *encoding == current),
            None => all
                .iter()
                .position(|encoding| *encoding == editor.encoding()),
        };
        match index.and_then(|index| all.get(index + 1)).copied() {
            Some(encoding) => self.editor_set_encoding(encoding.label()),
            None => self.editor_set_encoding("auto"),
        }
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
        if editor.window.line_ending() == ending && !editor.window.mixed() {
            return Outcome::Done;
        }
        editor.window.set_line_ending(ending);
        editor.window.set_mixed(false);
        editor.buffer.mark_dirty();
        Outcome::Done
    }

    /// Клик по концу строки в статусе первой версии: `LF` ↔ `CRLF`. Файл с одиночным `CR`
    /// переключается в `LF`: `CR` в первой версии не было, и возврат «назад» к нему
    /// человек делает только через `editor eol CR`.
    pub fn editor_toggle_line_ending(&mut self) -> Outcome {
        let Some(current) = self.editor.as_ref().map(|editor| editor.line_ending()) else {
            return Outcome::Error("no-editor".to_string());
        };
        let next = match current {
            tn_fs::LineEnding::Lf => tn_fs::LineEnding::Crlf,
            tn_fs::LineEnding::Crlf | tn_fs::LineEnding::Cr => tn_fs::LineEnding::Lf,
        };
        self.editor_set_line_ending(next.label())
    }

    /// Переход к строке (нумерация с единицы, как в диалоге `Ctrl+G`).
    pub fn editor_goto_line(&mut self, line: usize) -> Outcome {
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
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
        if self.editor.as_ref().is_some_and(|editor| editor.unnamed) {
            return Outcome::Error("unnamed-file".to_string());
        }
        self.reload_editor(false)
    }

    /// То же, но сознательно поверх несохранённых правок.
    pub fn editor_reload_force(&mut self) -> Outcome {
        if self.editor.as_ref().is_some_and(|editor| editor.unnamed) {
            return Outcome::Error("unnamed-file".to_string());
        }
        self.reload_editor(true)
    }

    fn reload_editor(&mut self, force: bool) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if !force && editor.is_dirty() {
            // Не отказ кодом в пустоту: вопрос с кнопками «Перечитать» / «Отмена»,
            // и по умолчанию выбран отказ — `Enter` не должен терять правку.
            let question = Dialog::editor_reload(&self.editor_file_name());
            return self.dialog_open(question);
        }
        let path = editor.window.path().to_path_buf();
        let cursor = editor.cursor();
        let readonly = editor.readonly;
        let query = editor.window.query().to_string();
        let choice = editor.encoding_choice;
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        // Выбранная человеком страница держится и после `F5`: перечитывание — не повод
        // вернуться к автоопределению (у просмотра то же правило).
        match tn_fs::read_text_file_as(&path, EDIT_LIMIT, choice) {
            Ok(file) => {
                let mut window =
                    TextWindow::new(path, file.encoding, file.line_ending, file.truncated);
                window.set_line_info(file.mixed, file.eols.clone());
                // Поиск — часть состояния окна, а не файла: `F5` не забывает «3/7».
                window.set_query(&query);
                // Файл, выросший за предел, тоже открыт не весь: печатать в него нельзя.
                self.editor = Some(Editor::from_file(
                    window,
                    &file,
                    choice,
                    file.truncated || readonly,
                ));
                if let Some(editor) = self.editor.as_mut() {
                    editor.buffer.set_cursor(cursor.0, cursor.1);
                    // «3/7» — часть состояния поиска, а не файла: список совпадений
                    // пересобирается по тому же запросу, текущее — ближайшее к каретке.
                    editor.refresh_matches();
                    editor.follow_cursor(visible);
                }
                self.refresh_editor_check();
                self.refresh_editor_colors();
                Outcome::Done
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    /// «Игнорировать» в баннере внешней правки: метка на диске становится
    /// точкой отсчёта, буфер остаётся наш. `F2` после этого всё равно спросит.
    pub fn editor_ignore_external_change(&mut self) -> Outcome {
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        let stamp = tn_fs::file_stamp(editor.window.path()).ok();
        editor.window.ignore_stamp(stamp);
        editor.external_change = false;
        Outcome::Done
    }

    /// Напечатанный символ или вставленный текст.
    pub fn editor_type(&mut self, text: &str) -> Outcome {
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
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

    /// Преобразование текста: выделение, а если его нет — весь файл. Маркер комментария — по
    /// расширению (`transform::comment_for`): у `data.bin` его нет, и тогда отказ `no-comment`.
    pub fn editor_transform(&mut self, kind: tn_core::transform::Transform) -> Outcome {
        self.editor_edit(|editor| {
            let comment = tn_core::transform::comment_for(editor.path());
            if matches!(
                kind,
                tn_core::transform::Transform::Comment | tn_core::transform::Transform::Uncomment
            ) && comment.is_none()
            {
                return Err(Outcome::Error("no-comment".to_string()));
            }
            Ok(editor.buffer.transform(kind, comment))
        })
    }

    /// Общая дверь правок буфера: страж записи и окна, сама правка — замыканием.
    /// `Ok(true)` — изменено: проверка и отметка правки здесь. `Ok(false)` — менять нечего:
    /// не ошибка правки, но и не «ok» — нажатие обязано сказать, что ничего не сделало.
    fn editor_edit(&mut self, edit: impl FnOnce(&mut Editor) -> Result<bool, Outcome>) -> Outcome {
        if let Some(denied) = self.editor_write_denied() {
            return denied;
        }
        let Some(editor) = self.editor.as_mut() else {
            return Outcome::Error("no-editor".to_string());
        };
        match edit(editor) {
            Ok(true) => {
                editor.check_pending = true;
                self.note_editor_change();
                Outcome::Done
            }
            Ok(false) => Outcome::Error("nothing-to-change".to_string()),
            Err(outcome) => outcome,
        }
    }

    /// Маркер Markdown: вокруг выделения или в начале строки. Разметка — обычный текст, поэтому
    /// работает в любом файле; меню зовёт её из раздела «Markdown», где таких кнопок и ждут.
    pub fn editor_md(&mut self, mark: tn_core::markdown::MdMark) -> Outcome {
        self.editor_edit(|editor| Ok(editor.buffer.markdown(mark)))
    }

    /// Клавиши редактора: одна дверь для окна и протокола.
    /// Пролог (только чтение, видимые строки) и хвост (следование за кареткой, отметка правки)
    /// здесь, сами клавиши разложены по семьям ниже. Страж «только чтение» срабатывает раньше
    /// любой семьи и раньше разбора клавиши.
    pub fn editor_press(&mut self, text: &str) -> Option<Outcome> {
        let read_only = self.editor_read_only();
        if read_only && Self::editor_press_writes(text) {
            return Some(Outcome::Error("read-only".to_string()));
        }
        let visible = self.text_rows_count(tn_core::winmenu::WindowKind::Editor);
        self.editor.as_ref()?;
        let page = visible.max(1);
        let outcome = match self.editor_press_family(text, page, read_only) {
            None => return None,
            Some(EditorPress::Return(outcome)) => return Some(outcome),
            Some(EditorPress::Continue(outcome)) => outcome,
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

    /// Семьи клавиш окна правки — по порядку, первый ответивший и выигрывает.
    fn editor_press_family(
        &mut self,
        text: &str,
        page: usize,
        read_only: bool,
    ) -> Option<EditorPress> {
        if let Some(pressed) = self.editor_press_edit(text) {
            return Some(pressed);
        }
        if let Some(pressed) = self.editor_press_move(text, page) {
            return Some(pressed);
        }
        if let Some(pressed) = self.editor_press_select(text, page) {
            return Some(pressed);
        }
        if let Some(pressed) = self.editor_press_file(text) {
            return Some(pressed);
        }
        if let Some(pressed) = self.editor_press_find(text) {
            return Some(pressed);
        }
        if let Some(pressed) = self.editor_press_clipboard(text) {
            return Some(pressed);
        }
        self.editor_press_typing(text, read_only)
    }

    /// Правка текста: клавиши окна правки `F4`.
    fn editor_press_edit(&mut self, text: &str) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        let pressed = match text {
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
            "ctrl-backspace" => {
                if editor.buffer.delete_word_back() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "ctrl-delete" => {
                if editor.buffer.delete_word_forward() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            // Строка: дублировать, снять, подвинуть — одной записью отмены каждая.
            "ctrl-d" => {
                if editor.buffer.duplicate_line() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "ctrl-shift-k" => {
                if editor.buffer.delete_line() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "alt-up" => {
                if editor.buffer.move_line_up() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "alt-down" => {
                if editor.buffer.move_line_down() {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "tab" => {
                if editor.buffer.indent(&" ".repeat(tn_core::indent::TAB_SIZE)) {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
            "shift-tab" => {
                if editor.buffer.outdent(tn_core::indent::TAB_SIZE) {
                    editor.check_pending = true;
                }
                Outcome::Done
            }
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
            _ => return None,
        };
        Some(EditorPress::Continue(pressed))
    }

    /// Движение каретки: клавиши окна правки `F4`.
    fn editor_press_move(&mut self, text: &str, page: usize) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        let pressed = match text {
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
            // Движение и удаление по словам: клавиши забирает слой окна, иначе
            // `Ctrl+←` уводил бы панель в соседний каталог (`Command::OpenInLeft`),
            // а человек ждал каретки (I20).
            "ctrl-left" => {
                editor.buffer.move_word_left();
                Outcome::Done
            }
            "ctrl-right" => {
                editor.buffer.move_word_right();
                Outcome::Done
            }
            _ => return None,
        };
        // Простое движение снимает выделение — ровно как в просмотре
        // (`viewer_press_cursor`): иначе после протяжки мышью или `Ctrl+A`
        // стрелка «тянула` бы выделение дальше вместо того, чтобы его снять (`F4-11`).
        editor.buffer.clear_selection();
        Some(EditorPress::Continue(pressed))
    }

    /// Выделение `Shift`-стрелками: клавиши окна правки `F4`.
    fn editor_press_select(&mut self, text: &str, page: usize) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        let pressed = match text {
            "shift-ctrl-left" => {
                editor.buffer.start_selection();
                editor.buffer.move_word_left();
                Outcome::Done
            }
            "shift-ctrl-right" => {
                editor.buffer.start_selection();
                editor.buffer.move_word_right();
                Outcome::Done
            }
            // `Shift` со стрелкой тянет выделение: якорь ставится при первом
            // движении и стоит, пока `Shift` не отпустят.
            "shift-up" => {
                editor.buffer.start_selection();
                editor.buffer.move_up(1);
                Outcome::Done
            }
            "shift-down" => {
                editor.buffer.start_selection();
                editor.buffer.move_down(1);
                Outcome::Done
            }
            "shift-left" => {
                editor.buffer.start_selection();
                editor.buffer.move_left();
                Outcome::Done
            }
            "shift-right" => {
                editor.buffer.start_selection();
                editor.buffer.move_right();
                Outcome::Done
            }
            "shift-home" => {
                editor.buffer.start_selection();
                editor.buffer.home();
                Outcome::Done
            }
            "shift-end" => {
                editor.buffer.start_selection();
                editor.buffer.end();
                Outcome::Done
            }
            "shift-pageup" => {
                editor.buffer.start_selection();
                editor.buffer.move_up(page);
                Outcome::Done
            }
            "shift-pagedown" => {
                editor.buffer.start_selection();
                editor.buffer.move_down(page);
                Outcome::Done
            }
            _ => return None,
        };
        Some(EditorPress::Continue(pressed))
    }

    /// Файл и режимы буфера: клавиши окна правки `F4`.
    fn editor_press_file(&mut self, text: &str) -> Option<EditorPress> {
        let _ = self.editor.as_ref()?;
        match text {
            // `Ctrl+S` — то же, что `F2`. Глобально эта клавиша уводит фокус в
            // фильтр панели, но в окне правки человек ждёт записи файла.
            "ctrl-s" => Some(EditorPress::Return(self.editor_save())),
            "ctrl-n" => Some(EditorPress::Return(self.editor_new())),
            "ctrl-/" => Some(EditorPress::Return(
                self.editor_transform(tn_core::transform::Transform::Comment),
            )),
            "ctrl-e" => Some(EditorPress::Return(self.editor_cycle_encoding())),
            "ctrl-shift-e" => Some(EditorPress::Return(self.editor_toggle_line_ending())),
            "ctrl-r" => Some(EditorPress::Return(self.editor_toggle_read_only())),
            "f5" => Some(EditorPress::Return(self.editor_reload())),
            // `F10` — меню этого окна (свернуть/раскрыть); стрелки и `Enter` — слою меню.
            "f10" => Some(EditorPress::Return(
                self.window_menu_toggle(tn_core::winmenu::WindowKind::Editor),
            )),
            "f2" => Some(EditorPress::Return(self.editor_save())),
            _ => None,
        }
    }

    /// Поиск по буферу, ошибки проверки, скобка: клавиши окна правки `F4`.
    fn editor_press_find(&mut self, text: &str) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        let pressed = match text {
            // `Ctrl+M` — привычка первой версии, `Ctrl+B` — наша: обе ведут к паре.
            // Скобки нет — клавиша всё равно наша: `None` уводил её в глобальную
            // карту, и `Ctrl+B` в блокноте включал «ветку» панели (аудит, H).
            "ctrl-b" | "ctrl-m" => {
                if editor.buffer.jump_to_bracket() {
                    Outcome::Done
                } else {
                    return Some(EditorPress::Return(Outcome::Error(
                        "no-bracket".to_string(),
                    )));
                }
            }
            // `F8` в правке — к ошибке проверки, `Shift+F8` — обратно; в просмотре
            // та же клавиша листает ошибки журнала.
            "f8" => return Some(EditorPress::Return(self.editor_goto_problem(1))),
            "shift-f8" => return Some(EditorPress::Return(self.editor_goto_problem(-1))),
            // `F3` в правке — следующее совпадение, а не «открыть просмотр»:
            // `View` на этой клавише стоит глобально, и окно текста её забирает.
            // `n`/`Shift+N` здесь не годятся — это буквы, они печатаются.
            "f3" => return Some(EditorPress::Return(self.editor_next_match(1))),
            "shift-f3" => return Some(EditorPress::Return(self.editor_next_match(-1))),
            _ => return None,
        };
        Some(EditorPress::Continue(pressed))
    }

    /// Буфер обмена и закрытие окна: клавиши окна правки `F4`.
    fn editor_press_clipboard(&mut self, text: &str) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        let pressed = match text {
            // Буфер обмена — текст, а не файлы: слой правки забирает клавиши у
            // глобальной карты (I20). Иначе `Ctrl+V` вставлял файлы в каталог
            // панели под окном — не «ничего», а чужое действие.
            "ctrl-a" => return Some(EditorPress::Return(self.editor_select_all())),
            "ctrl-c" => return Some(EditorPress::Return(self.editor_copy())),
            "ctrl-x" => return Some(EditorPress::Return(self.editor_cut())),
            "ctrl-v" => return Some(EditorPress::Return(self.editor_paste())),
            // `Ctrl+W` — привычка первой версии; у нас закрыть окно — `Esc`, но обе двери ведут к
            // одному, и слой забирает клавишу у глобальной `CloseTab`, пока окно открыто (I20).
            // `Esc` при выделении сначала снимает его: «сначала ближнее» (I20).
            "escape" | "ctrl-w" => {
                if editor.buffer.has_selection() && text == "escape" {
                    editor.buffer.clear_selection();
                    Outcome::Done
                } else {
                    return Some(EditorPress::Return(self.editor_close()));
                }
            }
            _ => return None,
        };
        Some(EditorPress::Continue(pressed))
    }

    /// Набор текста: клавиши окна правки `F4`.
    fn editor_press_typing(&mut self, text: &str, read_only: bool) -> Option<EditorPress> {
        let editor = self.editor.as_mut()?;
        // GUI передаёт символ раскладки как текст (`key_char`), поэтому сохраняем исходный регистр
        // и пунктуацию до разбора chord (который намеренно нормализует имена клавиш).
        let typed = {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if !ch.is_control() => Some(ch),
                _ => {
                    let chord = tn_core::keys::Chord::parse(text)?;
                    if chord.ctrl || chord.alt {
                        return None;
                    }
                    match chord.key {
                        tn_core::keys::Key::Char(ch) if !ch.is_control() => Some(if chord.shift {
                            ch.to_uppercase().next().unwrap_or(ch)
                        } else {
                            ch
                        }),
                        tn_core::keys::Key::Space => Some(' '),
                        tn_core::keys::Key::Plus => Some('+'),
                        tn_core::keys::Key::Minus => Some('-'),
                        tn_core::keys::Key::Star => Some('*'),
                        tn_core::keys::Key::Slash => Some('/'),
                        _ => None,
                    }
                }
            }
        }?;
        if read_only {
            return Some(EditorPress::Return(Outcome::Error("read-only".to_string())));
        }
        if editor.buffer.insert(&typed.to_string()) {
            editor.check_pending = true;
        }
        Some(EditorPress::Continue(Outcome::Done))
    }

    /// `Ctrl+N`: новый пустой безымянный буфер («Без имени»).
    pub fn editor_new(&mut self) -> Outcome {
        if self.editor.as_ref().is_some_and(Editor::is_dirty) {
            return Outcome::Error("unsaved-changes".to_string());
        }
        self.editor_intent = None;
        self.set_text_focus(Some(tn_core::winmenu::WindowKind::Editor));
        self.text_rows[tn_core::winmenu::WindowKind::Editor.index()] = None;
        let window = TextWindow::new(
            PathBuf::from("Без имени"),
            tn_fs::TextEncoding::Utf8,
            tn_fs::LineEnding::Lf,
            false,
        );
        self.editor = Some(Editor {
            window,
            buffer: tn_core::edit::Buffer::from_text(""),
            stamp: tn_fs::FileStamp {
                len: 0,
                modified: None,
            },
            check: tn_core::check::CheckStatus::Unsupported,
            check_pending: false,
            colors: Vec::new(),
            external_change: false,
            content_hash: 0,
            bytes: Vec::new(),
            encoding_choice: None,
            readonly: false,
            last_check: Instant::now(),
            problem_return: None,
            unnamed: true,
            bracket: None,
            matches_stale: true,
        });
        Outcome::Done
    }

    /// «Открыть…» в окне правки: форма пути с до 5 недавними путями из `view_history`.
    pub fn open_editor_open_dialog(&mut self) -> Outcome {
        let initial = self
            .editor
            .as_ref()
            .filter(|editor| !editor.unnamed)
            .map(|editor| editor.path().to_path_buf())
            .unwrap_or_else(|| self.pane(self.active).location().to_path_buf());
        let recent: Vec<String> = self
            .view_history
            .iter()
            .take(5)
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        self.dialog_open(Dialog::open_editor_path(&initial, &recent))
    }

    /// Открыть выбранный в диалоге путь в правке (не затирая несохранённый буфер).
    pub(super) fn open_edit_path_from_dialog(&mut self, path: &Path) -> Outcome {
        if path.as_os_str().is_empty() {
            return Outcome::Error("bad-path: empty".to_string());
        }
        if self.editor.as_ref().is_some_and(Editor::is_dirty) {
            return Outcome::Error("unsaved-changes".to_string());
        }
        self.open_edit_path_now(path)
    }

    /// Сосед по каталогу в окне правки: `+1` — следующий файл, `-1` — предыдущий.
    pub fn editor_step_file(&mut self, delta: isize) -> Outcome {
        let Some(editor) = self.editor.as_ref() else {
            return Outcome::Error("no-editor".to_string());
        };
        if editor.unnamed {
            return Outcome::Error("unnamed-file".to_string());
        }
        if editor.is_dirty() {
            return Outcome::Error("unsaved-changes".to_string());
        }
        let current = editor.path().to_path_buf();
        let files: Vec<PathBuf> = self
            .pane(self.active)
            .rows()
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        let Some(index) = files.iter().position(|path| path == &current) else {
            return Outcome::Error("editor-not-in-pane".to_string());
        };
        let next = index as isize + delta;
        if next < 0 || next as usize >= files.len() {
            return Outcome::Error("edge-of-list".to_string());
        }
        let path = files[next as usize].clone();
        self.open_edit_path_now(&path)
    }

    fn editor_can_step(&self, delta: isize) -> bool {
        let Some(editor) = self.editor.as_ref() else {
            return false;
        };
        if editor.unnamed || editor.is_dirty() {
            return false;
        }
        let current = editor.path();
        let files: Vec<&Path> = self
            .pane(self.active)
            .rows()
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File)
            .map(|entry| entry.path())
            .collect();
        let Some(index) = files.iter().position(|path| *path == current) else {
            return false;
        };
        let next = index as isize + delta;
        next >= 0 && (next as usize) < files.len()
    }

    fn editor_has_clipboard_text(&self) -> bool {
        self.last_clipboard
            .as_deref()
            .is_none_or(|text| !text.is_empty())
    }

    fn editor_toolbar_tooltip(&self, button: &tn_core::toolbar::Button) -> String {
        use tn_core::toolbar::ButtonKind;
        match button.kind {
            ButtonKind::Key { chord } => {
                let mapped = match chord {
                    "ctrl-n" => self.shortcut_label(Command::EditorNew),
                    // `F5` в окне правки — перечитывание с диска, а не «обновить панель»
                    // из карты: у `Refresh` первая привязка `Ctrl+R`, и подсказка врала
                    // (`Ctrl+R` здесь переключает «только чтение»).
                    "f5" => self.shortcut_label(Command::ReloadEditor),
                    "ctrl-f" => self.shortcut_label(Command::FindText),
                    "ctrl-=" => self.shortcut_label(Command::ZoomIn),
                    "ctrl--" => self.shortcut_label(Command::ZoomOut),
                    _ => None,
                }
                .or_else(|| tn_core::keys::Chord::parse(chord).map(|c| c.label()));
                tn_core::menu::tooltip(button.title, mapped.as_deref())
            }
            ButtonKind::Action { door: "find" } => tn_core::menu::tooltip(
                button.title,
                self.shortcut_label(Command::FindText).as_deref(),
            ),
            ButtonKind::Action { door: "replace" } => tn_core::menu::tooltip(
                button.title,
                self.shortcut_label(Command::ReplaceText).as_deref(),
            ),
            ButtonKind::Action { .. } | ButtonKind::Toggle { .. } => button.title.to_string(),
            ButtonKind::Missing { why } => format!("пока не сделано: {why}"),
        }
    }

    /// Полоса кнопок окна правки `F4` с живой доступностью и подсказками из модели.
    pub fn editor_toolbar(&self) -> Vec<ToolbarItem> {
        let editor = self.editor.as_ref();
        let has_selection = editor.is_some_and(|editor| editor.buffer.has_selection());
        let writable = editor.is_some_and(|editor| !editor.readonly);
        let can_comment = writable
            && editor
                .and_then(|editor| tn_core::transform::comment_for(editor.path()))
                .is_some();
        let has_clipboard = writable && self.editor_has_clipboard_text();

        tn_core::toolbar::EDITOR_BUTTONS
            .iter()
            .map(|button| {
                let stub = matches!(button.kind, tn_core::toolbar::ButtonKind::Missing { .. });
                let enabled = if stub {
                    false
                } else {
                    match button.id {
                        "new" | "open" => editor.is_some_and(|editor| !editor.is_dirty()),
                        "find" | "replace" | "specials" => editor.is_some(),
                        "reload" => editor.is_some_and(|editor| !editor.unnamed),
                        "save" => editor.is_some_and(|editor| {
                            editor.is_dirty() && !editor.window.truncated() && !editor.readonly
                        }),
                        "saveas" => editor.is_some_and(|editor| !editor.window.truncated()),
                        "prev" => self.editor_can_step(-1),
                        "next" => self.editor_can_step(1),
                        "cut" | "delete" => writable && has_selection,
                        "copy" => has_selection,
                        "paste" => has_clipboard,
                        "undo" => writable && editor.is_some_and(|editor| editor.buffer.can_undo()),
                        "redo" => writable && editor.is_some_and(|editor| editor.buffer.can_redo()),
                        "comment" | "uncomment" => can_comment,
                        "zoom-in" => {
                            editor.is_some() && zoom_step(self.text_zoom, 1) != self.text_zoom
                        }
                        "zoom-out" => {
                            editor.is_some() && zoom_step(self.text_zoom, -1) != self.text_zoom
                        }
                        _ => false,
                    }
                };
                let checked = button.id == "specials" && self.text_specials;
                ToolbarItem {
                    id: button.id,
                    group: button.group,
                    title: button.title,
                    icon: button.icon,
                    enabled,
                    checked,
                    stub,
                    tooltip: self.editor_toolbar_tooltip(button),
                }
            })
            .collect()
    }

    /// Нажать кнопку тулбара окна правки по её `id` (без второго пути поведения).
    pub fn editor_toolbar_press(&mut self, id: &str) -> Outcome {
        let Some(button) = tn_core::toolbar::find_button(id) else {
            return Outcome::Error(format!("unknown-toolbar-button: {id}"));
        };
        if let tn_core::toolbar::ButtonKind::Missing { why } = button.kind {
            return Outcome::Error(format!("not-implemented: {why}"));
        }
        if self.editor.is_none() {
            return Outcome::Error("no-editor".to_string());
        }
        if id == "delete"
            && !self
                .editor
                .as_ref()
                .is_some_and(|e| e.buffer.has_selection())
        {
            return Outcome::Error("nothing-selected".to_string());
        }
        let item = self.editor_toolbar().into_iter().find(|item| item.id == id);
        if item.as_ref().is_some_and(|item| !item.enabled) {
            return match id {
                "prev" | "next" => self.editor_step_file(if id == "prev" { -1 } else { 1 }),
                "save" | "saveas" => Outcome::Error("nothing-to-save".to_string()),
                "undo" => Outcome::Error("nothing-to-undo".to_string()),
                "redo" => Outcome::Error("nothing-to-redo".to_string()),
                "cut" | "copy" | "delete" => Outcome::Error("nothing-selected".to_string()),
                "paste" => Outcome::Error("clipboard-empty".to_string()),
                "comment" | "uncomment" => Outcome::Error("no-comment-syntax".to_string()),
                _ => Outcome::Error(format!("toolbar-disabled: {id}")),
            };
        }
        match button.kind {
            tn_core::toolbar::ButtonKind::Key { chord } => {
                self.press_in(tn_core::winmenu::WindowKind::Editor, chord)
            }
            tn_core::toolbar::ButtonKind::Action { door } => self.with_dialog_owner(
                DialogOwner::Window(tn_core::winmenu::WindowKind::Editor),
                |this| this.window_action_for(tn_core::winmenu::WindowKind::Editor, door),
            ),
            tn_core::toolbar::ButtonKind::Toggle { id: "specials" } => self.specials_toggle(),
            tn_core::toolbar::ButtonKind::Toggle { id: other } => {
                Outcome::Error(format!("unknown-toolbar-toggle: {other}"))
            }
            tn_core::toolbar::ButtonKind::Missing { why } => {
                Outcome::Error(format!("not-implemented: {why}"))
            }
        }
    }

    /// Видимые строки правки с номером строки файла — единственный вход для мыши
    /// (`editor click`/`editor drag`) и для проверки паритета.
    ///
    /// Без этой двери окно и протокол по-разному отвечали на вопрос «какая строка
    /// файла под номером N окна»: при переносе (`text_wrap`) одна строка файла
    /// занимает несколько видимых, и продолжение номера не получает. `None` у
    /// продолжения — строка файла та же, что у предыдущей видимой строки.
    pub fn editor_row_list(&self) -> Vec<(Option<usize>, String)> {
        self.editor_rows()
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

    /// Печать полосы тулбара `F4` по 10 группам для протокола `editor toolbar`.
    pub fn render_editor_toolbar(&self) -> String {
        let items = self.editor_toolbar();
        let mut out = String::new();
        for group in tn_core::toolbar::GROUPS {
            out.push_str(&format!("[{}] {}\n", group.id, group.title));
            for item in items.iter().filter(|item| item.group == group.id) {
                let state = if item.stub {
                    "stub ✗"
                } else if !item.enabled {
                    "disabled"
                } else if item.checked {
                    "checked"
                } else {
                    "enabled"
                };
                out.push_str(&format!(
                    "  {}  {}  ({})  [{}]\n",
                    item.id, item.title, item.tooltip, state
                ));
            }
        }
        out
    }

    /// Экран редактора (`F4`) для протокола: заголовок, строки, курсор.
    pub fn render_editor(&self) -> String {
        let Some(editor) = self.editor.as_ref() else {
            return "none\n".to_string();
        };
        let (row, _col) = editor.cursor();
        let top = editor.window_top(self.text_rows_count(tn_core::winmenu::WindowKind::Editor));
        let error_line = editor.error_line();
        let rows: Vec<String> = self
            .editor_rows()
            .iter()
            .enumerate()
            .map(|(offset, line)| {
                let number = top + offset;
                let caret = if number == row { ">" } else { " " };
                // Маркер в gutter — на строке с ошибкой разбора, как в первой версии.
                let marker = if error_line == Some(number + 1) {
                    "!"
                } else {
                    " "
                };
                format!("{caret}{marker}{}  {}", line.number, line.text)
            })
            .collect();
        let kind = tn_core::winmenu::WindowKind::Editor;
        // Футер — из того же снимка, что шапка и `state` (`F4-19`): место, режим файла,
        // проверка разбора и хвост действий правки.
        let check = editor.check_label();
        let hint = if editor.truncated() {
            format!(
                "открыто начало ({}): `F3` покажет начало, `F5` перечитает",
                human_size(editor.buffer().text().len() as u64)
            )
        } else {
            String::new()
        };
        let extra = [check, hint]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let footer = self
            .text_header(kind)
            .map(|header| header.footer(tn_core::textwin::TextKind::Editor, &extra))
            .unwrap_or_else(|| "-- F2 записать · Esc закрыть".to_string());
        self.render_screen(TextScreen {
            title: self.editor_title(),
            kind: tn_core::winmenu::WindowKind::Editor,
            rows,
            footer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{expect_clean_save, shell_with_editor, work_dir};

    /// `auto` — такое же решение, как кодовая страница: правка возвращает определитель и
    /// говорит об этом `state.editor.encoding_auto`, а `Ctrl+E` по кругу заканчивается авто,
    /// как в просмотре (`F4-12`).
    #[test]
    fn encoding_auto_returns_the_detector_and_the_cycle_ends_with_auto() {
        // cp1251 без BOM: «йи» в автоопределителе читается как cp1251, но проверять
        // будем не догадку, а выбор человека.
        let (mut shell, _path) = shell_with_editor("encoding-auto", &[0xE9, 0xE8, b'\n']);
        assert!(
            shell.editor().expect("правка").encoding_auto(),
            "открытие — авто"
        );

        assert_eq!(
            shell.editor_set_encoding("Windows-1251"),
            Outcome::Done,
            "страница выбирается руками"
        );
        let editor = shell.editor().expect("правка");
        assert_eq!(editor.encoding().label(), "Windows-1251");
        assert!(!editor.encoding_auto(), "выбор человека виден в `state`");
        assert!(
            shell.state_json().contains("\"encoding_auto\":false"),
            "{}",
            shell.state_json()
        );

        assert_eq!(
            shell.editor_set_encoding("auto"),
            Outcome::Done,
            "`auto` принимается, а не `unknown-encoding`"
        );
        let editor = shell.editor().expect("правка");
        assert!(editor.encoding_auto());
        assert!(
            shell.state_json().contains("\"encoding_auto\":true"),
            "{}",
            shell.state_json()
        );
        assert_eq!(
            shell.editor_set_encoding("nonsense"),
            Outcome::Error("unknown-encoding: nonsense".to_string()),
            "неизвестное имя — честный отказ"
        );

        // Полный круг `Ctrl+E`: от авто через все страницы — и снова авто.
        let last = *tn_fs::TextEncoding::ALL.last().expect("список не пуст");
        assert_eq!(shell.editor_set_encoding(last.label()), Outcome::Done);
        assert_eq!(
            shell.editor_cycle_encoding(),
            Outcome::Done,
            "после последней страницы — авто"
        );
        assert!(shell.editor().expect("правка").encoding_auto());
    }

    /// Смена кодировки — тот же файл: каретка стоит там же, запрос поиска на месте, окно
    /// подтянуто к каретке, а не к началу файла (`F4-12`, пункт 4).
    #[test]
    fn changing_the_encoding_keeps_the_caret_and_the_query() {
        let (mut shell, _path) = shell_with_editor("encoding-caret", b"one\ntwo\nthree\nfour\n");
        assert_eq!(shell.editor_goto_line(3), Outcome::Done);
        assert_eq!(shell.editor_search("o"), Outcome::Done);
        let before = shell.editor().expect("правка").cursor();
        assert_eq!(shell.editor_set_encoding("Windows-1251"), Outcome::Done);
        let editor = shell.editor().expect("правка");
        assert_eq!(editor.cursor(), before, "каретка не уехала в начало");
        assert_eq!(editor.query(), "o", "запрос поиска на месте");
        assert!(
            editor.matches() > 0,
            "счёт совпадений переживает смену страницы"
        );
        assert!(editor.current_match().is_some(), "и текущее осталось");
        assert_eq!(editor.encoding().label(), "Windows-1251");
    }

    #[test]
    fn a_search_for_spaces_is_not_treated_as_an_empty_query() {
        let (mut shell, _path) = shell_with_editor("editor-space-search", b"left right\n");
        assert_eq!(shell.editor_search(" "), Outcome::Done);
        assert_eq!(shell.editor().expect("правка").matches(), 1);
    }

    /// Поиск правки говорит «сколько»: вхождения, а не строки, и текущее из них. То же
    /// число видно в подсказке окна и в `state.editor` (`F4-13`).
    #[test]
    fn search_counts_occurrences_and_names_the_current_one() {
        let (mut shell, _path) = shell_with_editor("editor-search-count", b"foo foo\nbar\nfoo\n");
        assert_eq!(shell.editor_search("foo"), Outcome::Done);
        let editor = shell.editor().expect("правка");
        assert_eq!(editor.matches(), 3, "три вхождения, а не две строки");
        assert_eq!(editor.current_match(), Some(1));
        assert_eq!(editor.hit(), Some(1));
        assert_eq!(editor.cursor(), (0, 0), "каретка на первом совпадении");

        let screen = shell.render_editor();
        assert!(
            screen.contains("-- найдено 1/3 · строка 1 из 4"),
            "{screen}"
        );

        assert_eq!(shell.editor_next_match(1), Outcome::Done);
        let editor = shell.editor().expect("правка");
        assert_eq!(
            editor.cursor(),
            (0, 4),
            "второе вхождение — в той же строке"
        );
        assert_eq!(editor.current_match(), Some(2));
        assert_eq!(shell.editor_next_match(1), Outcome::Done);
        assert_eq!(
            shell.editor().expect("правка").hit(),
            Some(3),
            "третье вхождение — в третьей строке"
        );
        assert_eq!(shell.editor_next_match(1), Outcome::Done);
        assert_eq!(
            shell.editor().expect("правка").current_match(),
            Some(1),
            "с последнего — по кругу к первому"
        );

        let state: serde_json::Value =
            serde_json::from_str(&shell.state_json()).expect("state — JSON");
        assert_eq!(state["editor"]["matches"], 3);
        assert_eq!(state["editor"]["current"], 1);

        // Поиск без совпадений: `0` и `null`, а не прошлое число.
        assert_eq!(
            shell.editor_search("нет-такого"),
            Outcome::Error("no-match".to_string())
        );
        let state: serde_json::Value =
            serde_json::from_str(&shell.state_json()).expect("state — JSON");
        assert_eq!(state["editor"]["matches"], 0);
        assert!(state["editor"]["current"].is_null());
    }

    /// Листание совпадений идёт по кэшу, но правка между шагами не должна
    /// врать: первый `F3` после правки пересчитывает список по актуальному
    /// тексту, дальше — снова кэш.
    #[test]
    fn stepping_after_an_edit_refreshes_the_cached_matches() {
        let (mut shell, _path) =
            shell_with_editor("editor-search-stale", b"foo foo\nbar\nfoo\n");
        assert_eq!(shell.editor_search("foo"), Outcome::Done);
        assert_eq!(shell.editor().expect("правка").matches(), 3);

        // Каретка на первом вхождении; вставка перед ним добавляет четвёртое.
        assert_eq!(shell.editor_type("foo "), Outcome::Done);
        assert_eq!(shell.editor_next_match(1), Outcome::Done);
        let editor = shell.editor().expect("правка");
        assert_eq!(editor.matches(), 4, "шаг после правки пересчитал совпадения");
        // Каретка стоит ровно на вхождении (0, 4): шаг вперёд ищет строго
        // следующее, поэтому landing — на третьем, а не на том же.
        assert_eq!(editor.cursor(), (0, 8), "следующее вхождение — за вставленным");

        assert_eq!(shell.editor_next_match(1), Outcome::Done);
        assert_eq!(
            shell.editor().expect("правка").cursor(),
            (2, 0),
            "дальше листка по кэшу без правок"
        );
    }

    /// `F5` на грязном буфере спрашивает, а не отказывает кодом в пустоту; по умолчанию выбран
    /// отказ — `Enter` не должен терять правку случайно.
    #[test]
    fn reload_asks_before_dropping_a_dirty_buffer() {
        let (mut shell, path) = shell_with_editor("reload", b"old\n");
        shell.editor_type("draft");
        assert_eq!(
            shell.editor_reload(),
            Outcome::Question("Перечитать с диска?".to_string())
        );
        let dialog = shell.dialog().cloned().expect("вопрос открыт");
        assert_eq!(
            dialog.kind,
            tn_core::dialog::DialogKind::Confirm(ConfirmAction::EditorReload)
        );
        assert_eq!(
            dialog.choices,
            vec![Choice::Reload, Choice::Cancel],
            "две кнопки, и отказ по умолчанию"
        );
        assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
        // «Отмена» ничего не портит: черновик на месте.
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "draftold\n",
            "черновик на месте после отказа"
        );

        // «Перечитать» берёт версию с диска.
        std::fs::write(&path, b"fresh\n").expect("правка снаружи");
        assert_eq!(
            shell.editor_reload(),
            Outcome::Question("Перечитать с диска?".to_string())
        );
        assert_eq!(shell.dialog_choose(Choice::Reload), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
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
        assert_eq!(
            shell.editor().map(|editor| editor.cursor()),
            Some((2, 0)),
            "отказ не двигает каретку"
        );
    }

    /// `F8` в правке встаёт на строку ошибки проверки, `Shift+F8` возвращает
    /// каретку туда, где она была. В просмотре эта клавиша листает ошибки
    /// журнала — там строк другой природы.
    #[test]
    fn f8_in_the_editor_goes_to_the_error_line_and_back() {
        let dir = work_dir("check-f8");
        let path = dir.join("bad.json");
        std::fs::write(&path, b"{\n  \"a\": 1,\n  \"b\": ,\n}\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        assert_eq!(shell.editor_error_line(), Some(3));
        assert_eq!(shell.editor_goto_problem(1), Outcome::Done);
        assert_eq!(
            shell.editor().map(|editor| editor.cursor().0),
            Some(2),
            "каретка на строке ошибки"
        );
        assert_eq!(shell.editor_goto_problem(-1), Outcome::Done);
        assert_eq!(shell.editor().map(|editor| editor.cursor().0), Some(0));
        // Возвращаться некуда — это ответ, а не тишина.
        assert!(matches!(
            shell.editor_goto_problem(-1),
            Outcome::Error(ref code) if code == "no-problem-return"
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Файл больше предела проверки не разбирается вовсе: в состоянии видно
    /// `TooLarge`, а не «ошибок нет». Это и есть «не замирать на 3 МБ».
    #[test]
    fn a_file_beyond_the_check_limit_is_not_parsed_at_all() {
        let dir = work_dir("check-limit");
        let path = dir.join("big.json");
        let text = format!("[{}]", " ".repeat(CHECK_LIMIT));
        std::fs::write(&path, text.as_bytes()).expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        let status = shell.editor_check().cloned();
        assert!(
            matches!(status, Some(tn_core::check::CheckStatus::TooLarge(_))),
            "ожидалось too-large, а пришло {status:?}"
        );
        // Правка не превращает «велик» в «ошибок нет».
        assert_eq!(shell.editor_type(" "), Outcome::Done);
        let status = shell.editor_check().cloned();
        assert!(
            matches!(status, Some(tn_core::check::CheckStatus::TooLarge(_))),
            "после правки ожидалось too-large, а пришло {status:?}"
        );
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
        assert_eq!(
            shell.open_edit_path(&path),
            Outcome::Done,
            "редактор открылся"
        );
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
        assert!(
            shell
                .editor_check_label()
                .unwrap_or_default()
                .starts_with("JSON: строка 1")
        );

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

    /// Окна живут отдельно: правка и просмотр не портят друг друга и панели — ровно то, о чём
    /// установленное поведение: окна редактора и просмотра не пересекаются с панелями.
    #[test]
    fn the_editor_the_viewer_and_the_panels_do_not_disturb_each_other() {
        let dir = work_dir("two-windows");
        let first = dir.join("first.txt");
        std::fs::write(&first, b"one\ntwo\n").expect("файл");
        std::fs::write(dir.join("other.txt"), "другой\n".as_bytes()).expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        // Панель настроена: курсор на втором файле, фильтр и отметка.
        assert_eq!(shell.set_cursor_row(2), Outcome::Done);
        assert_eq!(shell.set_filter(""), Outcome::Done);
        let panel_cursor = shell.pane(shell.active()).cursor();
        let panel_location = shell.pane(shell.active()).location().to_path_buf();

        assert!(matches!(shell.open_edit_path(&first), Outcome::Done));
        shell.editor_type("draft ");
        assert!(
            shell
                .editor()
                .map(|editor| editor.is_dirty())
                .unwrap_or(false)
        );

        // Просмотр открывается поверх правки — второй слой, свой файл.
        assert!(matches!(
            shell.open_view_path(&dir.join("other.txt")),
            Outcome::Done
        ));
        assert!(shell.editor().is_some(), "правка не закрылась");
        assert!(shell.viewer().is_some(), "просмотр открылся рядом");
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "draft one\ntwo\n",
            "правка не тронута просмотром"
        );
        // Клавиши идут в правку: она верхний слой, и просмотр не листается.
        let viewer_scroll = shell.viewer().map(|viewer| viewer.scroll()).unwrap_or(0);
        assert_eq!(shell.press("ctrl-end"), Outcome::Done);
        assert_eq!(
            shell.viewer().map(|viewer| viewer.scroll()),
            Some(viewer_scroll),
            "просмотр не листался, пока клавиша шла в правку"
        );
        // Закрытие просмотра не трогает правку — даже изменённую.
        assert_eq!(shell.viewer_close(), Outcome::Done);
        assert!(shell.viewer().is_none());
        assert!(
            shell
                .editor()
                .map(|editor| editor.is_dirty())
                .unwrap_or(false),
            "черновик правки на месте после закрытия просмотра"
        );
        // Закрытие правки возвращает панель такой, какой она была.
        assert_eq!(
            shell.editor_close(),
            Outcome::Question("Сохранить изменения?".to_string())
        );
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert!(shell.editor().is_some(), "«Отмена» оставила окно открытым");
        assert_eq!(
            shell.pane(shell.active()).cursor(),
            panel_cursor,
            "курсор панели не сдвинулся за всё время"
        );
        assert_eq!(
            shell.pane(shell.active()).location(),
            panel_location.as_path(),
            "панель осталась в своём каталоге"
        );
        assert_eq!(
            shell.editor_close(),
            Outcome::Question("Сохранить изменения?".to_string())
        );
        assert_eq!(shell.dialog_choose(Choice::Discard), Outcome::Done);
        assert!(shell.editor().is_none());
        assert_eq!(
            std::fs::read_to_string(&first).expect("файл"),
            "one\ntwo\n",
            "«Не сохранять» не записало файл"
        );
    }

    /// Клавиши правки не уходят в панели: окно — верхний слой (I20). `Ctrl+←` водит каретку по
    /// словам, а панель под окном не меняет каталог и не двигает курсор.
    #[test]
    fn editing_keys_move_the_caret_and_not_the_panel() {
        let (mut shell, _path) = shell_with_editor("keys", b"one two\n");
        let where_we_were = shell.pane(shell.active()).location().to_path_buf();
        let cursor_before = shell.pane(shell.active()).cursor();
        for chord in [
            "ctrl-right",
            "ctrl-left",
            "ctrl-backspace",
            "alt-up",
            "alt-down",
            "ctrl-d",
            "ctrl-shift-k",
        ] {
            // Клавиша отработала в окне и не ушла в глобальную карту.
            assert!(
                !matches!(shell.press(chord), Outcome::Error(ref code) if code == "no-editor"),
                "клавиша {chord} ушла мимо окна"
            );
        }
        assert_eq!(
            shell.pane(shell.active()).location(),
            where_we_were.as_path(),
            "панель осталась на месте"
        );
        assert_eq!(
            shell.pane(shell.active()).cursor(),
            cursor_before,
            "курсор панели не двигался"
        );
    }

    /// Быстрые победы правки: слова, дублирование строки, сохранение.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn word_motion_lines_and_ctrl_s_do_what_the_hand_expects() {
        let (mut shell, path) = shell_with_editor("fast-wins", b"one two\n");
        assert_eq!(shell.press("ctrl-right"), Outcome::Done);
        assert_eq!(shell.editor().map(|editor| editor.cursor()), Some((0, 4)));
        // Слово слева снимается вместе с пробелом перед ним.
        assert_eq!(shell.press("ctrl-backspace"), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "two\n"
        );
        // `Ctrl+D` — строка ещё раз, каретка на копии.
        assert_eq!(shell.press("ctrl-d"), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "two\ntwo\n"
        );
        // `Ctrl+Shift+K` — строку за собой.
        assert_eq!(shell.press("ctrl-shift-k"), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "two\n"
        );
        // `Ctrl+S` пишет файл, как `F2`: этого ждёт рука, а не карта панелей.
        shell.editor_type("X");
        let outcome = shell.press("ctrl-s");
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read_to_string(&path).expect("файл"), "two\nX");
    }

    /// Комментарий ставится по расширению: у `.txt` его нет — честный отказ.
    #[test]
    fn the_comment_marker_depends_on_the_file_kind() {
        let (mut shell, _path) = shell_with_editor("comment-txt", b"one\n");
        assert_eq!(
            shell.press("ctrl-/"),
            Outcome::Error("no-comment".to_string())
        );
        assert_eq!(
            shell.editor_transform(tn_core::transform::Transform::Uncomment),
            Outcome::Error("no-comment".to_string()),
            "раскомментировать без синтаксиса комментариев — тот же явный отказ"
        );

        let dir = work_dir("comment-rs");
        let path = dir.join("main.rs");
        std::fs::write(&path, b"let x = 1;\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
        assert_eq!(shell.press("ctrl-/"), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "// let x = 1;\n"
        );
        // Второе нажатие снимает маркер — и это одна запись отмены.
        assert_eq!(shell.press("ctrl-/"), Outcome::Done);
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "let x = 1;\n"
        );
        assert!(matches!(
            shell.editor_transform(tn_core::transform::Transform::Comment),
            Outcome::Done
        ));
    }

    /// Преобразования и разметка Markdown — двери, а не клавиши: их зовёт меню.
    #[test]
    fn transforms_and_markdown_go_through_the_window_doors() {
        let (mut shell, _path) = shell_with_editor("transforms", b"b\na\n");
        assert_eq!(
            shell.editor_transform(tn_core::transform::Transform::Sort),
            Outcome::Done
        );
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "a\nb\n"
        );
        // Уже отсортировано — нажатие ничего не сделало, и это видно.
        assert_eq!(
            shell.editor_transform(tn_core::transform::Transform::Sort),
            Outcome::Error("nothing-to-change".to_string())
        );
        assert_eq!(shell.press("ctrl-a"), Outcome::Done);
        assert_eq!(
            shell.window_action("md bold"),
            // Выделение снимается вставкой маркеров: текст один, и он обёрнут.
            Outcome::Done
        );
        assert_eq!(
            shell
                .editor()
                .map(|editor| editor.buffer().text())
                .unwrap_or_default(),
            "**a\nb\n**"
        );
        assert_eq!(
            shell.window_action("md nosuch"),
            Outcome::Error("unknown-mark: nosuch".to_string())
        );
    }

    /// Меню окна: разделы, `✗` у нереализованного и нажатие пункта.
    #[test]
    fn the_window_menu_shows_what_is_missing_and_presses_the_rest() {
        use tn_core::winmenu::WindowKind;
        let (mut shell, path) = shell_with_editor("window-menu", b"one\n");
        let bar = shell.window_menu_bar(WindowKind::Editor);
        for title in ["Файл", "Правка", "Текст", "Markdown", "Вид", "Кодировка"]
        {
            assert!(bar.contains(title), "в строке меню нет «{title}»: {bar}");
        }
        let text = shell.window_menu_text(WindowKind::Editor);
        assert!(
            text.contains("✗ Сохранить копию…"),
            "у `✗` нет отметки: {text}"
        );
        // «Сохранить как…» работает — отметки `✗` у него нет.
        assert!(
            !text.contains("✗ Сохранить как…"),
            "работающий пункт помечен `✗`: {text}"
        );
        assert!(
            text.contains("Перечитать с диска") && text.contains("F5"),
            "у работающего пункта нет подписи клавиши: {text}"
        );
        // Подпись раздела «Кодировка» собирается из состояния.
        assert!(text.contains("Сейчас: UTF-8"), "{text}");

        // Пункт без реализации честно отказывает, а не молчит.
        assert!(matches!(
            shell.window_menu_choose(WindowKind::Editor, "file", 4),
            Outcome::Error(ref error) if error.starts_with("menu-missing")
        ));
        // «Сохранить как…» открывает диалог пути — тот же, что `editor save-as` без пути.
        assert!(matches!(
            shell.window_menu_choose(WindowKind::Editor, "file", 3),
            Outcome::Question(_)
        ));
        assert!(matches!(
            shell.dialog().map(|dialog| dialog.kind),
            Some(tn_core::dialog::DialogKind::SaveEditorAs)
        ));
        shell.dialog_cancel();
        assert!(matches!(
            shell.window_menu_choose(WindowKind::Editor, "nosuch", 0),
            Outcome::Error(ref error) if error.starts_with("unknown-menu-section")
        ));
        // Работающий пункт идёт той же дверью, что клавиша: «Сохранить» пишет файл.
        shell.editor_type("X");
        let outcome = shell.window_menu_choose(WindowKind::Editor, "file", 0);
        // Замена публикует новую версию и убирает резерв: `Done`, рядом с файлом ничего не копится.
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read_to_string(&path).expect("файл"), "Xone\n");
        let leftovers: Vec<String> = std::fs::read_dir(path.parent().expect("каталог"))
            .expect("каталог")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "резервов не осталось: {leftovers:?}");
        // Пункт-состояние только показывает: нажимать в нём нечего.
        let view = shell
            .window_menus(WindowKind::Editor)
            .into_iter()
            .find(|menu| menu.id == "view")
            .expect("раздел «Вид»");
        let state_index = view
            .items
            .iter()
            .position(|item| item.state)
            .expect("пункт-состояние");
        assert_eq!(
            shell.window_menu_choose(WindowKind::Editor, "view", state_index),
            Outcome::Done
        );
    }

    /// У вопросов удаления есть видимая «Отмена», а не только `Esc` (контракт: у вопроса об изменении данных есть кнопка
    /// «Отмена» помимо вариантов «Да» и «Нет»). Правило общее: вопрос, который
    /// что-то теряет, обязан назвать отказ кнопкой.
    #[test]
    fn losing_questions_always_offer_a_visible_cancel() {
        let dir = work_dir("editor-cancel-buttons");
        std::fs::write(dir.join("gone.txt"), b"x").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        // Номер строки — с единицы, как видит человек: строка 1 — «..», файл во второй.
        assert_eq!(shell.set_cursor_row(2), Outcome::Done);
        // Окончательное удаление спрашивает, и у вопроса есть видимая «Отмена».
        let outcome = shell.dispatch(Command::DeletePermanent);
        assert!(matches!(outcome, Outcome::Question(_)), "{outcome:?}");
        let dialog = shell.dialog().cloned().expect("вопрос открыт");
        assert!(
            dialog.choices.contains(&Choice::Cancel),
            "у вопроса удаления нет «Отмены»: {:?}",
            dialog.choices
        );
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert_eq!(
            std::fs::read(dir.join("gone.txt")).unwrap(),
            b"x",
            "отмена ничего не удалила"
        );

        // `F8` спрашивает и для корзины: до «да» файл на месте, после — в
        // корзине. На Windows настоящий вызов попал бы в Recycle Bin текущего пользователя;
        // его изолированно проверяет Windows-тест tn-fs, поэтому здесь — только preflight.
        #[cfg(unix)]
        {
            let outcome = shell.dispatch(Command::Delete);
            assert!(matches!(outcome, Outcome::Question(_)), "{outcome:?}");
            let dialog = shell.dialog().cloned().expect("вопрос об удалении открыт");
            assert!(
                dialog.choices.contains(&Choice::Cancel),
                "у вопроса об удалении нет «Отмены»: {:?}",
                dialog.choices
            );
            assert!(dir.join("gone.txt").exists(), "до «да» файл на месте");
            let answered = shell.dialog_accept();
            assert!(
                !matches!(answered, Outcome::Error(_)),
                "«да» на вопросе об удалении не должно отказывать: {answered:?}"
            );
            assert!(shell.dialog().is_none(), "вопрос закрыт ответом");
            assert_eq!(shell.wait_jobs(Duration::from_secs(30)), Outcome::Done);
            assert!(!dir.join("gone.txt").exists(), "файл уехал в корзину");
        }
        #[cfg(windows)]
        {
            let roots = tn_fs::trashbin::Roots::from_env().expect("корень Shell-корзины");
            tn_fs::trashbin::availability_in(&roots, &[dir.join("gone.txt")])
                .expect("источник доступен для Recycle Bin");
            assert!(
                dir.join("gone.txt").exists(),
                "preflight не перемещает файл"
            );
        }
        // Вопрос о корзине как модель тоже сохраняет видимую «Отмену»: он нужен там,
        // где отправка в системную корзину невозможна и человек выбирает постоянное удаление.
        let trash_dialog = Dialog::confirm(ConfirmAction::TrashDelete, &["gone.txt".to_string()]);
        assert!(trash_dialog.choices.contains(&Choice::Cancel));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `Ctrl+A`/`Ctrl+C`/`Ctrl+V` в правке — текст, а не файлы. Раньше эти клавиши уходили в
    /// глобальную карту: `Ctrl+V` вставлял файлы в каталог панели под открытым окном. Теперь
    /// слой правки забирает их себе (I20), а текст идёт через тот же `SystemClipboard`, что и
    /// «Копировать имена» в панелях.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn copy_and_paste_in_the_editor_move_text() {
        let dir = work_dir("editor-clip");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\ntwo\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        // Без выделения копировать нечего — и это сказано, а не сделано молча.
        assert_eq!(
            shell.press("ctrl-c"),
            Outcome::Error("nothing-selected".to_string())
        );
        assert_eq!(
            shell.press("ctrl-x"),
            Outcome::Error("nothing-selected".to_string())
        );

        assert_eq!(shell.press("ctrl-a"), Outcome::Done, "выделен весь файл");
        assert_eq!(
            shell.editor_selection(),
            Some(((0, 0), (2, 0))),
            "выделены обе строки с концом файла"
        );
        assert_eq!(shell.press("ctrl-c"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("one\ntwo\n"));

        // `Esc` при выделении снимает его, а не закрывает окно.
        assert_eq!(shell.press("escape"), Outcome::Done);
        assert_eq!(shell.editor_selection(), None);
        assert!(shell.editor().is_some(), "окно на месте");

        // Вставка в начало файла — текст ложится как текст.
        assert_eq!(shell.press("ctrl-home"), Outcome::Done);
        assert_eq!(shell.press("ctrl-v"), Outcome::Done);
        let outcome = shell.press("f2");
        expect_clean_save(&mut shell, outcome);
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"one\ntwo\none\ntwo\n"
        );
        // Отмена — одна запись на вставку.
        assert_eq!(shell.press("ctrl-z"), Outcome::Done);
        let outcome = shell.press("f2");
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read(&file).expect("байты"), b"one\ntwo\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ответ «Сохранить» в вопросе о закрытии, когда файл успели изменить снаружи. Два вопроса
    /// подряд — не ошибка: сперва «закрывать?», потом «заменить чужое?»; молчаливый `error:
    /// unsaved` означал бы, что человек не видит, чего именно ждёт программа.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn saving_from_the_close_question_respects_a_change_from_outside() {
        let dir = work_dir("editor-close-external");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done);
        std::fs::write(&file, b"theirs\n").expect("правка снаружи");

        assert_eq!(
            shell.press("escape"),
            Outcome::Question("Сохранить изменения?".to_string())
        );
        assert_eq!(
            shell.dialog_choose(Choice::Save),
            Outcome::Question("Файл изменён снаружи".to_string()),
            "второй вопрос — про замену, а не про «не сохранено»"
        );
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"theirs\n",
            "чужое цело"
        );
        assert!(shell.editor().is_some(), "окно ещё не закрыто");

        // «Заменить» пишет наше и закрывает: вопрос о закрытии уже отвечен.
        let outcome = shell.dialog_choose(Choice::Overwrite);
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read(&file).expect("байты"), b"xone\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Вырезание: текст уходит в буфер и исчезает; «только чтение» — отказ.
    #[test]
    fn cut_and_read_only_in_the_editor() {
        let dir = work_dir("editor-cut");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"alpha beta\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default())
            .expect("оболочка")
            .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        // Вырезаем слово `Shift+→` пять раз: "alpha" уходит в буфер и с диска.
        for _ in 0..5 {
            assert_eq!(shell.press("shift-right"), Outcome::Done);
        }
        assert_eq!(shell.editor_selection(), Some(((0, 0), (0, 5))));
        assert_eq!(shell.press("ctrl-x"), Outcome::Done);
        assert_eq!(shell.last_clipboard(), Some("alpha"));
        assert_eq!(
            shell.editor().map(|editor| editor.buffer().text()),
            Some(" beta\n".to_string())
        );
        assert!(shell.editor().is_some_and(|editor| editor.is_dirty()));

        // В режиме «только чтение» текст не меняется, но копировать можно.
        assert_eq!(shell.editor_set_read_only(true), Outcome::Done);
        assert_eq!(shell.press("ctrl-a"), Outcome::Done);
        assert_eq!(
            shell.press("ctrl-v"),
            Outcome::Error("read-only".to_string()),
            "вставка в read-only — отказ"
        );
        assert_eq!(
            shell.press("ctrl-c"),
            Outcome::Done,
            "копировать не запрещено"
        );
        assert_eq!(
            shell.press("ctrl-x"),
            Outcome::Error("read-only".to_string()),
            "вырезание меняет текст — тоже отказ"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Файл изменили снаружи: редактор говорит об этом до `F2`, а не после.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
            shell
                .editor_title()
                .unwrap_or_default()
                .contains("изменён на диске"),
            "заголовок предупреждает: {:?}",
            shell.editor_title()
        );
        // `F2` не затирает чужое молча: сначала вопрос «Заменить?».
        assert_eq!(
            shell.editor_save(),
            Outcome::Question("Файл изменён снаружи".to_string())
        );
        let dialog = shell.dialog().cloned().expect("вопрос открыт");
        assert_eq!(
            dialog.kind,
            tn_core::dialog::DialogKind::Confirm(ConfirmAction::EditorOverwrite)
        );
        assert!(
            dialog
                .context
                .as_deref()
                .unwrap_or_default()
                .contains("notes.txt"),
            "в вопросе назван файл: {:?}",
            dialog.context
        );
        // «Отмена» ничего не пишет: буфер и диск остаются как были.
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert_eq!(std::fs::read(&path).expect("байты"), b"one\ntwo\n");
        // А «Заменить» — это и есть осознанная запись поверх.
        assert_eq!(
            shell.press("f2"),
            Outcome::Question("Файл изменён снаружи".to_string())
        );
        let outcome = shell.dialog_choose(Choice::Overwrite);
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read(&path).expect("байты"), b"one\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Палитра пересчитывается только при `#` в буфере: набранный цвет виден, а
    /// файл без цветов не платит за `text()` на каждую букву (аудит, проход 2).
    #[test]
    fn the_palette_follows_typed_colors_and_stays_empty_without_them() {
        let dir = work_dir("palette-typing");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"one\n").expect("файл");
        let mut shell = Shell::new(&dir).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&path), Outcome::Done);
        assert!(shell.editor_colors().is_empty(), "в файле цветов нет");

        // Набрали цвет — он в палитре: правка идёт той же дверью, что буква с клавиатуры.
        assert_eq!(shell.editor_type("#00FF00 "), Outcome::Done);
        let colors = shell.editor_colors().to_vec();
        assert_eq!(colors.len(), 1, "набранный цвет виден: {colors:?}");
        assert_eq!(colors[0].hex, "#00FF00");

        // Стереть его — палитра пуста, а не помнит вчерашнее.
        for _ in 0..8 {
            assert_eq!(shell.press("backspace"), Outcome::Done);
        }
        assert!(
            shell.editor_colors().is_empty(),
            "цвет стёрт — и в палитре его нет"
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
        assert_eq!(
            shell.dialog_choose(tn_core::dialog::Choice::Ok),
            Outcome::Done
        );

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

    /// TOML проверяется тем же путём, а чужое расширение не проверяется вовсе.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
        let outcome = shell.press("f2");
        expect_clean_save(&mut shell, outcome);
        assert_eq!(shell.open_edit_path(&dir.join("b.txt")), Outcome::Done);
        assert_eq!(
            shell.editor_check().cloned(),
            Some(tn_core::check::CheckStatus::Unsupported),
            "обычный текст не проверяется"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
        let outcome = shell.editor_save();
        expect_clean_save(&mut shell, outcome);
        assert!(
            !shell.editor().expect("открыт").is_dirty(),
            "после записи чисто"
        );
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"!one\r\ntwo\r\n",
            "концы строк сохранены"
        );
    }

    #[test]
    fn successful_save_warning_names_the_candidate_and_marks_editor_continuation() {
        let warnings =
            vec!["файл опубликован; проверьте временное имя /tmp/.tn-part-1".to_string()];
        let dialog = save_warning_dialog(&warnings, true).unwrap();
        assert_eq!(dialog.title, "Сохранено с предупреждением");
        assert!(dialog.prompt.contains("/tmp/.tn-part-1"));
        assert_eq!(dialog.kind, DialogKind::EditorSaveWarning);
        assert_eq!(dialog.selected_choice(), Some(Choice::Ok));
        assert!(save_warning_dialog(&[], true).is_none());
        assert_eq!(
            save_warning_dialog(&warnings, false).unwrap().kind,
            DialogKind::Report
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hard_linked_editor_save_closes_without_a_warning_and_keeps_both_names() {
        let dir = work_dir("editor-linked-save-warning");
        let file = dir.join("note.txt");
        let second = dir.join("second.txt");
        std::fs::write(&file, b"one\n").unwrap();
        std::fs::hard_link(&file, &second).unwrap();
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.editor_type("edited "), Outcome::Done);
        assert!(matches!(shell.editor_close(), Outcome::Question(_)));
        assert_eq!(
            shell.dialog_choose(Choice::Save),
            Outcome::Done,
            "ответ «Сохранить» пишет и закрывает"
        );
        assert!(shell.editor().is_none());
        // Резерв прежней версии убран, оба имени видят правку, временных имён не осталось.
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "edited one\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "edited one\n");
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "рядом с файлами пусто: {leftovers:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn hard_linked_editor_save_refusal_keeps_the_buffer_and_both_names() {
        let dir = work_dir("editor-linked-unsupported");
        let file = dir.join("note.txt");
        let second = dir.join("second.txt");
        std::fs::write(&file, b"one\n").unwrap();
        std::fs::hard_link(&file, &second).unwrap();
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.editor_type("edited "), Outcome::Done);
        assert!(
            matches!(shell.editor_save(), Outcome::Error(message) if message.starts_with("unsupported"))
        );
        assert!(shell.editor().unwrap().is_dirty());
        assert_eq!(std::fs::read(&file).unwrap(), b"one\n");
        assert_eq!(std::fs::read(&second).unwrap(), b"one\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    #[test]
    fn ordinary_editor_save_refusal_keeps_the_buffer_and_original() {
        let (mut shell, path) = shell_with_editor("ordinary-save-unsupported", b"one");
        assert_eq!(shell.editor_type("edited"), Outcome::Done);
        let outcome = shell.editor_save();
        assert!(
            matches!(outcome, Outcome::Error(ref message) if message.contains("не снималось") && message.contains(".tn-part-"))
        );
        assert_eq!(std::fs::read(path).unwrap(), b"one");
        assert!(shell.editor().unwrap().is_dirty());
    }

    /// Windows умеет перенос без замены, поэтому обычное сохранение больше не отказывает.
    /// Проверяем запись на диск и отсутствие частей/резерва, а не только `Outcome`.
    #[cfg(windows)]
    #[test]
    fn ordinary_editor_save_uses_windows_atomic_noreplace() {
        let (mut shell, path) = shell_with_editor("ordinary-save-atomic", b"one\n");
        assert_eq!(shell.editor_type("edited "), Outcome::Done);
        let outcome = shell.editor_save();
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read(&path).unwrap(), b"edited one\n");
        let leftovers: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "рядом с файлом пусто: {leftovers:?}");
    }

    #[test]
    fn warning_acknowledgement_resumes_only_the_pending_editor_intent() {
        let dir = work_dir("editor-save-warning");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one").unwrap();
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        shell.editor_intent = Some(EditorIntent::Close);
        let warnings = vec!["временное имя /tmp/.tn-part-1".to_string()];
        assert!(matches!(
            shell.dialog_open(save_warning_dialog(&warnings, true).unwrap()),
            Outcome::Question(_)
        ));
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert!(
            shell.editor().is_none(),
            "после подтверждения отложенное закрытие выполнено"
        );
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert!(matches!(
            shell.dialog_open(save_warning_dialog(&warnings, true).unwrap()),
            Outcome::Question(_)
        ));
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert!(shell.editor().is_some(), "простое F2 не закрывает редактор");
        let next = dir.join("next.txt");
        std::fs::write(&next, b"next").unwrap();
        shell.editor_intent = Some(EditorIntent::Open(next.clone()));
        assert!(matches!(
            shell.dialog_open(save_warning_dialog(&warnings, true).unwrap()),
            Outcome::Question(_)
        ));
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(
            shell.editor().unwrap().path(),
            next.as_path(),
            "отложенное открытие возобновилось"
        );
        shell.editor_intent = Some(EditorIntent::Close);
        assert!(matches!(
            shell.dialog_open(Dialog::report("другой отчёт", String::new(), None)),
            Outcome::Question(_)
        ));
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert!(
            shell.editor().is_some(),
            "чужой отчёт не продолжает закрытие"
        );
        assert!(shell.editor_intent.is_some());
        assert!(matches!(
            shell.dialog_open(save_warning_dialog(&warnings, true).unwrap()),
            Outcome::Question(_)
        ));
        assert_eq!(shell.dialog_cancel(), Outcome::Done);
        assert!(shell.editor().is_some());
        assert!(shell.editor_intent.is_none(), "отказ отменил намерение");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn overwrite_question_names_the_uncertain_temporary_file() {
        let error = tn_fs::FsError::WithTemporary {
            cause: Box::new(tn_fs::FsError::ChangedOnDisk {
                path: PathBuf::from("/file"),
            }),
            temporary: PathBuf::from("/dir/.tn-part-1-edit-2"),
        };
        let question = editor_overwrite_question("file", &error);
        assert!(question.prompt.contains("/dir/.tn-part-1-edit-2"));
        assert!(question.prompt.contains("подменено"));
        assert_eq!(question.choices, vec![Choice::Overwrite, Choice::Cancel]);
        assert_eq!(question.selected_choice(), Some(Choice::Cancel));
        assert_eq!(error.code(), "changed-on-disk");
    }

    #[test]
    fn enter_on_overwrite_question_cancels_and_forgets_pending_close() {
        let dir = work_dir("editor-overwrite-default-cancel");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one").unwrap();
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.editor_type("mine"), Outcome::Done);
        std::fs::write(&file, b"theirs").unwrap();
        assert!(matches!(shell.editor_close(), Outcome::Question(_)));
        assert_eq!(
            shell.dialog_choose(Choice::Save),
            Outcome::Question("Файл изменён снаружи".to_string())
        );
        assert_eq!(
            shell.dialog().and_then(|dialog| dialog.selected_choice()),
            Some(Choice::Cancel)
        );
        assert_eq!(shell.dialog_accept(), Outcome::Done);
        assert_eq!(std::fs::read(&file).unwrap(), b"theirs");
        assert!(shell.editor().is_some_and(|editor| editor.is_dirty()));
        assert!(shell.editor_intent.is_none(), "отложенное закрытие забыто");
        let _ = std::fs::remove_dir_all(dir);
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
        // Не молчание и не код в пустоту: вопрос «Заменить?», и требуется явный выбор.
        assert_eq!(
            shell.editor_save(),
            Outcome::Question("Файл изменён снаружи".to_string())
        );
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"someone else",
            "чужой текст на месте"
        );
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"someone else",
            "после отмены тоже"
        );
    }

    #[test]
    fn background_editor_open_applies_only_the_current_unchanged_request() {
        let dir = work_dir("editor-open-background");
        let first = dir.join("one.txt");
        let second = dir.join("two.txt");
        std::fs::write(&first, b"one\\n").expect("файл");
        std::fs::write(&second, b"two\\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();

        let Outcome::Queued(id) = shell.open_edit_path_background(&first) else {
            panic!("чтение F4 ставится в очередь");
        };
        assert!(
            shell.editor().is_none(),
            "пока читается файл, редактор не создан"
        );
        assert_eq!(
            shell.wait_editor_open_job(id, std::time::Duration::from_secs(5)),
            Outcome::Done
        );
        assert_eq!(shell.editor().unwrap().path(), first.as_path());

        // Пока второй файл читается, изменение исходного буфера делает ответ устаревшим.
        let Outcome::Queued(stale_id) = shell.open_edit_path_background(&second) else {
            panic!("второй F4 ставится в очередь");
        };
        assert_eq!(shell.editor_type("draft"), Outcome::Done);
        assert_eq!(
            shell.wait_editor_open_job(stale_id, std::time::Duration::from_secs(5)),
            Outcome::Done
        );
        assert_eq!(
            shell.editor().unwrap().path(),
            first.as_path(),
            "устаревшее чтение не заменило буфер, изменённый после запроса"
        );
        assert!(shell.editor().unwrap().is_dirty());
        assert_eq!(
            shell.open_edit_path_background(&first),
            Outcome::Done,
            "F4 на dirty-файл уже открытый в редакторе не перечитывает его"
        );
        assert!(shell.editor().unwrap().is_dirty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn canceling_a_queued_background_editor_open_cannot_install_the_file() {
        let dir = work_dir("editor-open-cancel");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"note").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        shell.pause_jobs();
        let Outcome::Queued(id) = shell.open_edit_path_background(&file) else {
            panic!("чтение поставлено в очередь");
        };
        assert_eq!(shell.cancel_job(id), Outcome::Done);
        shell.resume_jobs();
        assert!(!shell.is_pending_editor_open_job(id));
        assert!(shell.editor().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn opening_another_file_asks_about_the_unsaved_buffer() {
        // Находка A: `F4`/`edit open` заменял буфер молча, и правка исчезала.
        let dir = work_dir("editor-open-dirty");
        let first = dir.join("one.txt");
        let second = dir.join("two.txt");
        std::fs::write(&first, b"one\n").expect("файл");
        std::fs::write(&second, b"two\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&first), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done, "буфер изменён");

        assert_eq!(
            shell.open_edit_path(&second),
            Outcome::Question("Открыть другой файл?".to_string()),
            "грязный буфер — вопрос, а не подмена"
        );
        assert_eq!(
            shell.editor().map(|editor| editor.path().to_path_buf()),
            Some(first.clone()),
            "пока ответа нет, правится прежний файл"
        );

        // «Отмена» оставляет всё как было — и путь больше не ждёт.
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert_eq!(
            shell.editor().map(|editor| editor.path().to_path_buf()),
            Some(first.clone()),
            "отмена ничего не открыла"
        );
        assert!(shell.editor().is_some_and(|editor| editor.is_dirty()));

        // «Не сохранять» открывает отложенный файл и выбрасывает правку.
        assert_eq!(
            shell.open_edit_path(&second),
            Outcome::Question("Открыть другой файл?".to_string())
        );
        assert_eq!(shell.dialog_choose(Choice::Discard), Outcome::Done);
        assert_eq!(
            shell.editor().map(|editor| editor.path().to_path_buf()),
            Some(second.clone()),
            "открыт второй файл"
        );
        assert!(!shell.editor().is_some_and(|editor| editor.is_dirty()));

        // Тот же файл — не вопрос: он и так открыт.
        assert_eq!(shell.open_edit_path(&second), Outcome::Done);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn saving_from_the_question_then_opens_the_other_file() {
        // «Сохранить» в вопросе об открытии: сначала `F2`, потом новый файл.
        let dir = work_dir("editor-open-save");
        let first = dir.join("one.txt");
        let second = dir.join("two.txt");
        std::fs::write(&first, b"one\n").expect("файл");
        std::fs::write(&second, b"two\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&first), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done);
        assert!(matches!(
            shell.open_edit_path(&second),
            Outcome::Question(_)
        ));
        let outcome = shell.dialog_choose(Choice::Save);
        expect_clean_save(&mut shell, outcome);
        assert_eq!(
            std::fs::read(&first).expect("файл"),
            b"xone\n",
            "правка первого файла записана"
        );
        assert_eq!(
            shell.editor().map(|editor| editor.path().to_path_buf()),
            Some(second.clone())
        );
    }

    #[test]
    fn read_only_refuses_every_way_of_editing() {
        // Находка C: `edit type` и `editor transform` меняли буфер в обход флага.
        let dir = work_dir("editor-readonly-doors");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\ntwo\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.editor_set_read_only(true), Outcome::Done);
        let denied = Outcome::Error("read-only".to_string());

        assert_eq!(shell.editor_type("Q"), denied);
        assert_eq!(
            shell.editor_transform(tn_core::transform::Transform::Upper),
            denied
        );
        assert_eq!(shell.editor_md(tn_core::markdown::MdMark::Bold), denied);
        assert_eq!(shell.editor_replace("one", "two"), denied);
        assert_eq!(shell.editor_press("enter"), Some(denied.clone()));
        assert_eq!(shell.editor_press("x"), Some(denied.clone()));
        assert_eq!(shell.editor_press("ctrl-z"), Some(denied));
        assert!(
            !shell.editor().is_some_and(|editor| editor.is_dirty()),
            "ни одна дверь не оставила «изменён»"
        );
        // Смотреть по-прежнему можно: стрелки, выделение, копирование.
        assert_eq!(shell.editor_press("down"), Some(Outcome::Done));
        assert_eq!(shell.editor_select_all(), Outcome::Done);
    }

    #[test]
    fn panel_only_keys_do_not_reach_the_panel_from_a_text_window() {
        // Находки H и I: `F7` открывал «Новый каталог» для панели под окном,
        // а `Ctrl+B` без скобки включал «ветку».
        let dir = work_dir("editor-panel-keys");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\ntwo\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        let branch = shell.branch(Side::Left);
        assert_eq!(
            shell.press("f7"),
            Outcome::Error("window-open: create_dir".to_string()),
            "диалог панели из окна правки не открывается"
        );
        assert!(shell.dialog().is_none(), "никакого «Нового каталога»");
        assert_eq!(
            shell.press("ctrl-b"),
            Outcome::Error("no-bracket".to_string()),
            "клавиша осталась у окна"
        );
        assert_eq!(
            shell.branch(Side::Left),
            branch,
            "«ветка» панели не переключилась"
        );
        // `F9` — меню: оно принадлежит оболочке и работает.
        assert_ne!(
            shell.press("f9"),
            Outcome::Error("window-open: menu_open".to_string())
        );
    }

    #[test]
    fn a_key_in_the_viewer_window_does_not_type_into_the_editor() {
        // Находка B: `press` шёл фиксированным порядком, и `n` в окне просмотра
        // правило буфер правки под ним.
        let dir = work_dir("editor-press-in");
        let text = dir.join("note.txt");
        let view = dir.join("view.txt");
        std::fs::write(&text, b"one\ntwo\n").expect("файл");
        std::fs::write(&view, b"alpha\nbeta\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&text), Outcome::Done);
        assert_eq!(shell.open_view_path(&view), Outcome::Done);
        assert!(shell.editor().is_some() && shell.viewer().is_some());

        // Буква из окна просмотра не печатается в правку.
        let typed = shell.press_in(tn_core::winmenu::WindowKind::Viewer, "n");
        assert_ne!(typed, Outcome::Done, "в просмотре `n` — поиск, а не буква");
        assert_eq!(
            shell.editor().map(|editor| editor.buffer().text()),
            Some("one\ntwo\n".to_string()),
            "буфер правки цел"
        );
        assert!(!shell.editor().is_some_and(|editor| editor.is_dirty()));

        // Та же клавиша из окна правки — буква в буфер.
        assert_eq!(
            shell.press_in(tn_core::winmenu::WindowKind::Editor, "n"),
            Outcome::Done
        );
        assert!(
            shell
                .editor()
                .is_some_and(|editor| editor.buffer().text().contains('n')),
            "в правке `n` напечатана"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_dirty_editor_asks_before_closing() {
        let dir = work_dir("editor-dirty");
        let file = dir.join("note.txt");
        std::fs::write(&file, b"one\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);

        assert_eq!(
            shell.press("escape"),
            Outcome::Done,
            "чистый файл закрывается"
        );
        assert!(shell.editor().is_none());

        // Изменённый файл: `Esc` спрашивает, а не отказывает кодом в пустоту.
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done, "буква набрана");
        assert_eq!(
            shell.press("escape"),
            Outcome::Question("Сохранить изменения?".to_string()),
            "с изменениями Esc спрашивает"
        );
        let dialog = shell.dialog().cloned().expect("вопрос открыт");
        assert_eq!(
            dialog.kind,
            tn_core::dialog::DialogKind::Confirm(ConfirmAction::EditorSave)
        );
        assert_eq!(
            dialog.choices,
            vec![Choice::Save, Choice::Discard, Choice::Cancel],
            "три кнопки: сохранить, не сохранять, отмена"
        );
        // «Отмена» оставляет окно как было: ни закрытия, ни записи.
        assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
        assert!(shell.editor().is_some());
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"one\n",
            "не записано"
        );

        // «Не сохранять» закрывает и правку теряет — сознательно.
        assert_eq!(
            shell.press("escape"),
            Outcome::Question("Сохранить изменения?".to_string())
        );
        assert_eq!(shell.dialog_choose(Choice::Discard), Outcome::Done);
        assert!(shell.editor().is_none(), "окно закрыто");
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"one\n",
            "правка не записана"
        );

        // «Сохранить» пишет и закрывает — это и есть `F2` + `Esc` в один вопрос.
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.press("x"), Outcome::Done, "буква набрана");
        assert_eq!(
            shell.press("escape"),
            Outcome::Question("Сохранить изменения?".to_string())
        );
        let outcome = shell.dialog_choose(Choice::Save);
        expect_clean_save(&mut shell, outcome);
        assert!(shell.editor().is_none(), "окно закрыто");
        assert_eq!(
            std::fs::read(&file).expect("байты"),
            b"xone\n",
            "правка записана"
        );
    }

    #[test]
    fn track_fraction_uses_editor_height_and_preserves_the_caret() {
        let text = (0..40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (mut shell, _) = shell_with_editor("editor-track", text.as_bytes());
        shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(5));
        shell.set_viewer_rows(Some(30));
        let caret = shell.editor().expect("открыт").cursor();
        assert_eq!(shell.editor_scroll_fraction(0.5), Outcome::Done);
        assert_eq!(shell.editor_window_top(), 18);
        assert_eq!(shell.editor().expect("открыт").cursor(), caret);
        assert_eq!(
            shell.editor_scroll_fraction(f64::INFINITY),
            Outcome::Error("invalid-scroll-fraction".to_string())
        );
        assert_eq!(shell.editor_window_top(), 18);
        assert_eq!(shell.editor_scroll_fraction(2.0), Outcome::Done);
        assert_eq!(shell.editor_window_top(), 35);
        assert_eq!(shell.editor_scroll_fraction(-1.0), Outcome::Done);
        assert_eq!(shell.editor_window_top(), 0);
        assert_eq!(shell.editor().expect("открыт").cursor(), caret);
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
        // Открытие правки сбрасывает высоту от просмотра: окно сообщает свою,
        // и она живёт в своём слоте (`text_rows[Editor]`), а не в общем.
        shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(5));
        shell.set_viewer_rows(Some(30));
        assert_eq!(
            shell.editor_window_top(),
            0,
            "высота просмотра правке чужда"
        );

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
        assert_eq!(
            shell.press("backspace"),
            Outcome::Done,
            "в начале строки — склейка"
        );
        let editor = shell.editor().expect("открыт");
        assert_eq!(
            editor.buffer().line(0),
            Some("alpha"),
            "{:?}",
            editor.buffer().lines()
        );
        // Курсор панели за это время не сдвинулся: редактор забирает ввод.
        assert_eq!(shell.pane(Side::Left).cursor(), 0);
    }

    /// Аудит 011, A3: файл с атрибутом «только чтение» правился молча — запись через временное
    /// имя обходила бит. Теперь атрибут читается при открытии, и все правящие двери отвечают
    /// `read-only`, как после явного `editor readonly on`.
    #[cfg(unix)]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_read_only_file_opens_in_read_only_mode() {
        let dir = work_dir("editor-readonly-attribute");
        let file = dir.join("ro.txt");
        std::fs::write(&file, b"one\n").expect("файл");
        let mut permissions = std::fs::metadata(&file).expect("метаданные").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).expect("только чтение");

        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert!(
            shell.editor_read_only(),
            "атрибут файла не прочитан при открытии"
        );

        let denied = Outcome::Error("read-only".to_string());
        assert_eq!(shell.editor_type("Q"), denied.clone());
        assert_eq!(shell.editor_save(), denied);
        assert_eq!(
            std::fs::read_to_string(&file).expect("текст"),
            "one\n",
            "файл с битом изменён"
        );

        // После снятия режима файл сохраняется, а атрибут остаётся на месте.
        assert_eq!(shell.editor_set_read_only(false), Outcome::Done);
        assert_eq!(shell.editor_type("Q"), Outcome::Done);
        let outcome = shell.editor_save();
        expect_clean_save(&mut shell, outcome);
        assert_eq!(std::fs::read_to_string(&file).expect("текст"), "Qone\n");
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&file)
                .expect("метаданные")
                .permissions()
                .mode()
                & 0o777
        };
        assert!(
            mode & 0o222 == 0,
            "атрибут «только чтение» потерян: {mode:o}"
        );
    }

    /// Аудит 011, A2: файл удалили снаружи, человек подтвердил «Заменить на диске» — и получал
    /// `not-found`: текст из буфера сохранить было нечем. Теперь перезапись создаёт файл заново.
    #[test]
    fn overwrite_after_the_file_vanished_recreates_it_from_the_buffer() {
        let dir = work_dir("editor-overwrite-vanished");
        let file = dir.join("gone.txt");
        std::fs::write(&file, b"one\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        shell.settle_scans();
        assert_eq!(shell.open_edit_path(&file), Outcome::Done);
        assert_eq!(shell.editor_type("Q"), Outcome::Done);
        std::fs::remove_file(&file).expect("удалено снаружи");

        // Без подтверждения — отказ: сверить не с чем, а молча создать файл нельзя.
        assert!(matches!(shell.editor_save(), Outcome::Error(_)));
        assert!(!file.exists());
        // Подтверждение — файл появляется с содержимым буфера, окно чистое.
        assert_eq!(shell.editor_overwrite(), Outcome::Done);
        assert_eq!(std::fs::read_to_string(&file).expect("текст"), "Qone\n");
        assert!(!shell.editor().expect("правка открыта").is_dirty());
    }

    /// `F4-15`: правка не красит строку `ERROR:` как ошибку журнала — тон в правке говорит только
    /// про проверку. Маркер проверки стоит на своей строке и ни на какой другой.
    #[test]
    fn the_editor_marks_only_the_check_error_not_log_lines() {
        let dir = work_dir("editor-no-log-tones");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"ERROR: not a log\nplain\n").expect("файл");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
        let rows = shell.editor_rows();
        assert_eq!(rows[0].text, "ERROR: not a log", "{rows:?}");
        assert_eq!(
            rows[0].class,
            tn_core::highlight::LineClass::Plain,
            "строка `ERROR:` в правке — обычный текст, а не ошибка журнала"
        );
        assert!(
            rows.iter()
                .all(|row| row.class == tn_core::highlight::LineClass::Plain),
            "ни одна строка правки не окрашена журналом: {rows:?}"
        );

        // А вот ошибка проверки видна: файл `.json`, сломанный с первой строки.
        let json = dir.join("broken.json");
        std::fs::write(&json, b"{ oops\n").expect("файл");
        assert!(matches!(shell.open_edit_path(&json), Outcome::Done));
        let rows = shell.editor_rows();
        assert_eq!(
            rows.first().map(|row| row.class),
            Some(tn_core::highlight::LineClass::Log(
                tn_core::highlight::LogLevel::Error
            )),
            "строка с ошибкой проверки помечена: {rows:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editor_toolbar_reflects_state_and_presses_through_doors() {
        let dir = work_dir("editor-toolbar");
        let a = dir.join("a.rs");
        let b = dir.join("b.bin");
        std::fs::write(&a, b"let x = 1;\n").expect("файл a");
        std::fs::write(&b, b"raw\n").expect("файл b");
        let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
        assert!(matches!(shell.open_edit_path(&a), Outcome::Done));

        let items = shell.editor_toolbar();
        assert_eq!(items.iter().filter(|i| i.stub).count(), 3);
        let save = items.iter().find(|i| i.id == "save").expect("save");
        assert!(!save.enabled, "чистый буфер — Сохранить серая");
        let undo = items.iter().find(|i| i.id == "undo").expect("undo");
        assert!(!undo.enabled, "нет истории — Отменить серая");
        let comment = items.iter().find(|i| i.id == "comment").expect("comment");
        assert!(comment.enabled, "для .rs маркер комментария есть");

        assert_eq!(shell.editor_toolbar_press("comment"), Outcome::Done);
        assert_eq!(
            shell.editor().expect("editor").buffer().line(0),
            Some("// let x = 1;")
        );
        let dirty_items = shell.editor_toolbar();
        assert!(
            !dirty_items
                .iter()
                .find(|i| i.id == "new")
                .expect("new")
                .enabled
        );
        assert!(
            !dirty_items
                .iter()
                .find(|i| i.id == "open")
                .expect("open")
                .enabled
        );
        let items_after = shell.editor_toolbar();
        assert!(
            items_after
                .iter()
                .find(|i| i.id == "save")
                .expect("save")
                .enabled
        );
        assert!(
            items_after
                .iter()
                .find(|i| i.id == "undo")
                .expect("undo")
                .enabled
        );

        assert_eq!(shell.editor_toolbar_press("uncomment"), Outcome::Done);
        assert_eq!(
            shell.editor().expect("editor").buffer().line(0),
            Some("let x = 1;")
        );
        assert_eq!(shell.editor_toolbar_press("undo"), Outcome::Done);
        assert_eq!(
            shell.editor().expect("editor").buffer().line(0),
            Some("// let x = 1;")
        );
        assert_eq!(shell.editor_toolbar_press("undo"), Outcome::Done);
        assert_eq!(
            shell.editor().expect("editor").buffer().line(0),
            Some("let x = 1;")
        );

        assert_eq!(shell.editor_toolbar_press("specials"), Outcome::Done);
        assert!(
            shell
                .editor_toolbar()
                .iter()
                .find(|i| i.id == "specials")
                .expect("specials")
                .checked
        );
        assert!(shell.state_json().contains("\"specials\":true"));

        // .bin не имеет маркера комментария — обе кнопки серые.
        assert!(matches!(shell.open_edit_path(&b), Outcome::Done));
        let bin_items = shell.editor_toolbar();
        assert!(
            !bin_items
                .iter()
                .find(|i| i.id == "comment")
                .expect("comment")
                .enabled
        );
        assert!(
            !bin_items
                .iter()
                .find(|i| i.id == "uncomment")
                .expect("uncomment")
                .enabled
        );

        // Новый буфер («Без имени»): чистый — Сохранить серая; после правки — открывает Сохранить как.
        assert_eq!(shell.editor_toolbar_press("new"), Outcome::Done);
        assert!(
            !shell
                .editor_toolbar()
                .iter()
                .find(|i| i.id == "save")
                .expect("save")
                .enabled
        );
        assert_eq!(
            shell.press_in(tn_core::winmenu::WindowKind::Editor, "x"),
            Outcome::Done
        );
        assert!(
            shell
                .editor_toolbar()
                .iter()
                .find(|i| i.id == "save")
                .expect("save")
                .enabled
        );
        assert!(matches!(
            shell.editor_toolbar_press("save"),
            Outcome::Question(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Двойной клик в правке считает вхождения слова — как в просмотре.
    #[test]
    fn a_double_click_in_the_editor_counts_the_word_occurrences() {
        let (mut shell, _) = shell_with_editor("editor-word", b"foo bar\nfoo\n");
        assert_eq!(shell.editor_pointer_click(0, 1, 2), Outcome::Done);
        let (word, matches) = shell.editor_word().expect("слово под выделением");
        assert_eq!(word, "foo");
        assert_eq!(matches.len(), 2, "{matches:?}");
        assert!(
            shell.state_json().contains("\"label\":\"слово foo: 2\""),
            "{}",
            shell.state_json()
        );
    }

    /// Пара скобок под кареткой и уровни вложенности видимых строк.
    #[test]
    fn the_editor_reports_the_bracket_pair_and_indent_levels() {
        let (mut shell, _) =
            shell_with_editor("editor-brackets", b"fn main() {\n    call(a, b);\n}\n");
        assert_eq!(
            shell.editor_pointer_click(0, 7, 1),
            Outcome::Done,
            "каретка на `(`"
        );
        let (open, close) = shell.editor_bracket_pair().expect("пара скобок");
        assert_eq!(open, (0, 7));
        assert_eq!(close, (0, 8));
        let levels = shell.editor_indent_levels();
        assert_eq!(levels.get(0), Some(&0), "{levels:?}");
        assert_eq!(levels.get(1), Some(&1), "строка внутри скобок");
        assert_eq!(levels.get(2), Some(&0));
        // Каретка не рядом со скобкой — подсветки нет, и текст зря не собирается.
        assert_eq!(shell.editor_pointer_click(1, 2, 1), Outcome::Done);
        assert!(shell.editor_bracket_pair().is_none());
    }

    /// Протяжка за нижний край прокручивает окно правки и тянет выделение.
    #[test]
    fn dragging_past_the_edge_scrolls_the_editor() {
        let text = (0..40).map(|n| format!("line {n}\n")).collect::<String>();
        let (mut shell, _) = shell_with_editor("editor-drag-edge", text.as_bytes());
        shell.set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(10));
        assert_eq!(
            shell.editor_auto_scroll(1),
            Outcome::Error("not-dragging".to_string())
        );
        assert_eq!(shell.editor_pointer_click(0, 0, 1), Outcome::Done, "нажали");
        assert_eq!(shell.editor_auto_scroll(1), Outcome::Done);
        let editor = shell.editor().expect("правка");
        assert_eq!(editor.scroll(), 1, "окно сдвинулось на строку");
        assert_eq!(editor.cursor().0, 10, "каретка на последней видимой строке");
        assert!(shell.editor_selection().is_some(), "выделение растянулось");
        assert!(shell.text_drag_end(), "кнопку отпустили");
    }
}
