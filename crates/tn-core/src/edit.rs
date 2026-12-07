//! Буфер редактора: строки, курсор в символах, отмена.
//! Без ввода-вывода и GPUI: файл читает и пишет `tn-fs` (`textfile`), здесь только текст
//! и позиция — поэтому правка проверяется тестами без окна и без диска. Колонка — в
//! символах (иначе стрелка рвёт кириллицу), перевод строки — граница строки, отмена — снимки.

use std::ops::Range;

use crate::brackets;
use crate::indent;

/// Сколько шагов отмены помним. Дальше — старые забываются: журнал не должен
/// расти вместе с рабочим днём.
pub const UNDO_LIMIT: usize = 200;

/// Сколько байт журнала отмены держим в одной стопке.
/// Шаги ограничивают глубину отмены, байты — память: снимок стоит столько же, сколько файл,
/// поэтому 200 снимков трёхмегабайтного файла — это гигабайт, и секунда правки в большом логе
/// роняла процесс. Для обычного файла главным остаётся лимит шагов.
pub const UNDO_BUDGET: usize = 64 * 1024 * 1024;

/// Что было до правки: одна строка или весь файл.
/// Копия всего текста на **каждую** букву — 5–6 мс на клавишу в файле 4.5 МБ (20 нажатий =
/// 689 мс против 6 мс), поэтому правка внутри строки помнит только строку, а полный снимок
/// остаётся `Enter`, склейке, вставке, замене по файлу и разметке.
#[derive(Clone, Debug)]
enum Snapshot {
    /// Всё содержимое: правка трогает несколько строк или переставляет их.
    Full {
        lines: Vec<String>,
        row: usize,
        col: usize,
        anchor: Option<(usize, usize)>,
        revision: u64,
        /// Сколько памяти занял этот снимок — по нему считается бюджет журнала.
        bytes: usize,
    },
    /// Одна строка: набор буквы, `Backspace`/`Delete` внутри строки, `Shift+Tab`.
    Row {
        row: usize,
        line: String,
        col: usize,
        anchor: Option<(usize, usize)>,
        revision: u64,
    },
}

impl Snapshot {
    fn bytes(&self) -> usize {
        match self {
            Snapshot::Full { bytes, .. } => *bytes,
            Snapshot::Row { line, .. } => line.len(),
        }
    }
}

/// Текст, который правит человек.
#[derive(Clone, Debug)]
pub struct Buffer {
    lines: Vec<String>,
    row: usize,
    /// Позиция в строке **в символах**.
    col: usize,
    /// Якорь выделения: второй конец, каретка — первый.
    /// Выделение — **якорь плюс каретка**, две точки, а не диапазон: `Shift+↑` двигает каретку,
    /// якорь стоит, `↑` без `Shift` его снимает. Отдельного хранилища выбранного нет — две копии
    /// разъехались бы после первой же правки.
    anchor: Option<(usize, usize)>,
    /// Номер состояния текста: растёт на каждой правке, `saved_revision` — то, что на диске.
    /// «Изменён» значит «номера разошлись», а не «правили хоть раз»: `Ctrl+Z` до сохранённого
    /// состояния честно снимает флаг, и закрытие окна не спрашивает про правку, которой уже нет.
    revision: u64,
    saved_revision: u64,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

/// Символ слова: буквы, цифры и подчёркивание — как в остальных редакторах.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// `Ctrl+→`/`Ctrl+Delete`: конец слова от `from`, затем конец пробелов за ним —
/// начало следующего слова (или конец строки).
fn word_right_end(line: &[char], from: usize) -> usize {
    let mut col = from;
    while col < line.len() && is_word_char(line[col]) {
        col += 1;
    }
    while col < line.len() && !is_word_char(line[col]) {
        col += 1;
    }
    col
}

/// `Ctrl+←`/`Ctrl+Backspace`: начало слова слева от `from` — назад через пробелы
/// и через само слово.
fn word_left_start(line: &[char], from: usize) -> usize {
    let mut col = from.min(line.len());
    while col > 0 && !is_word_char(line[col - 1]) {
        col -= 1;
    }
    while col > 0 && is_word_char(line[col - 1]) {
        col -= 1;
    }
    col
}

/// К какому разряду относится знак: слово, пробелы или пунктуация. Двойной клик выделяет
/// **разряд целиком** — по нему же строится протяжка после него.
fn char_class(ch: char) -> u8 {
    if is_word_char(ch) {
        0
    } else if ch.is_whitespace() {
        1
    } else {
        2
    }
}

/// Границы разряда под колонкой `col`: `(начало, конец)` в знаках, конец — за последним
/// знаком разряда. Клик за концом строки зажимается к последнему знаку: выделять «пустоту»
/// после строки незачем, а падать на `col == len` нельзя. Пустая строка даёт `(0, 0)`.
pub fn word_bounds(line: &str, col: usize) -> (usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let at = col.min(chars.len() - 1);
    let class = char_class(chars[at]);
    let mut start = at;
    while start > 0 && char_class(chars[start - 1]) == class {
        start -= 1;
    }
    let mut end = at + 1;
    while end < chars.len() && char_class(chars[end]) == class {
        end += 1;
    }
    (start, end)
}

/// Как тянется выделение мышью: по знакам (один клик), по разрядам (два), по строкам (три).
/// Число кликов приходит из события окна и живёт в модели — окно ничего не решает.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Granularity {
    /// Каретка под курсором, протяжка — по знакам.
    #[default]
    Char,
    /// Слово под курсором, протяжка — по разрядам.
    Word,
    /// Логическая строка целиком, протяжка — по строкам.
    Line,
}

impl Granularity {
    /// Разряд по числу кликов: второй клик — слово, третий и дальше — строка.
    pub fn from_clicks(clicks: usize) -> Self {
        match clicks {
            2 => Self::Word,
            clicks if clicks >= 3 => Self::Line,
            _ => Self::Char,
        }
    }
}

/// Одна ступенька отступа — та же, что у строки: табуляция остаётся табуляцией.
fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

impl Buffer {
    /// Буфер из текста с `\n` в качестве перевода строки. Пустой файл — одна пустая строка:
    /// курсору нужно место, а `line_count` у пустого файла в редакторах равно единице.
    pub fn from_text(text: &str) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            lines,
            row: 0,
            col: 0,
            anchor: None,
            revision: 0,
            saved_revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Текст целиком, с `\n` на границах строк.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Сколько байтов в тексте (строки плюс переводы): по этой длине редактор
    /// решает, проверять файл сразу или отложить проверку на кадр.
    pub fn byte_len(&self) -> usize {
        let mut total = 0;
        for (index, line) in self.lines.iter().enumerate() {
            total += line.len();
            if index + 1 < self.lines.len() {
                total += 1;
            }
        }
        total
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, row: usize) -> Option<&str> {
        self.lines.get(row).map(String::as_str)
    }

    /// Строки буфера — для вьюхи, без копирования текста.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Позиция курсора: строка и колонка в символах.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// Номер состояния текста: по нему видно, менялся ли буфер с прошлого раза.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Файл записан: изменения больше не «несохранённые».
    pub fn mark_saved(&mut self) -> bool {
        let was = self.is_dirty();
        self.saved_revision = self.revision;
        was
    }

    /// Изменилось то, что живёт не в строках: кодировка, концы строк.
    /// Текст тот же, но файл на диске уже не совпадает с буфером.
    pub fn mark_dirty(&mut self) {
        self.touch();
    }

    /// Текст изменился: новая ревизия. Одна дверь на все правки — иначе
    /// «изменён» и журнал отмены разъедутся.
    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Курсор на позицию; колонка подрезается по длине строки.
    pub fn set_cursor(&mut self, row: usize, col: usize) {
        self.row = row.min(self.lines.len().saturating_sub(1));
        let width = self.lines[self.row].chars().count();
        self.col = col.min(width);
    }

    /// Сколько символов в текущей строке.
    pub fn line_width(&self) -> usize {
        self.lines[self.row].chars().count()
    }

    // выделение

    /// Начать выделение от каретки: `Shift+стрелка` в первый раз. Повторный вызов якорь не
    /// сдвигает — иначе удержание `Shift` «прилипало» бы к каретке и выделения не было бы вовсе.
    pub fn start_selection(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some((self.row, self.col));
        }
    }

    /// Снять выделение: `Esc`, `Ctrl+C` без `Shift`, обычная стрелка.
    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Якорь выделения как он есть (может совпадать с кареткой).
    pub fn anchor(&self) -> Option<(usize, usize)> {
        self.anchor
    }

    /// Выделение упорядоченной парой «начало → конец»; `None`, если пусто. Порядок задаётся
    /// позицией, а не тем, куда тянули: `Shift+↑` и `Shift+↓` до одной точки дают одно выделение.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = (self.row, self.col);
        if anchor == cursor {
            return None;
        }
        Some(if anchor < cursor {
            (anchor, cursor)
        } else {
            (cursor, anchor)
        })
    }

    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    /// Выбранный текст как он ляжет в буфер: строки через `\n`, без последнего.
    pub fn selected_text(&self) -> Option<String> {
        let ((start_row, start_col), (end_row, end_col)) = self.selection()?;
        let start = self.byte_offset(start_row, start_col);
        let end = self.byte_offset(end_row, end_col);
        if start_row == end_row {
            return self.lines[start_row].get(start..end).map(str::to_string);
        }
        let mut out = String::new();
        out.push_str(self.lines[start_row].get(start..).unwrap_or(""));
        for line in &self.lines[start_row + 1..end_row] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(self.lines[end_row].get(..end).unwrap_or(""));
        Some(out)
    }

    /// Сколько знаков в выделении — для `state.editor.selection`.
    pub fn selected_chars(&self) -> usize {
        self.selected_text().map_or(0, |text| text.chars().count())
    }

    /// `Ctrl+A`: выделить весь текст.
    pub fn select_all(&mut self) {
        self.row = 0;
        self.col = 0;
        self.anchor = Some((0, 0));
        let last = self.lines.len().saturating_sub(1);
        self.row = last;
        self.col = self.line_width();
    }

    /// Клик мышью с числом кликов: `1` — каретка и якорь под курсором, `2` — слово под ним,
    /// `3` — строка целиком. Одна дверь на окно и на модель: окно присылает `click_count`,
    /// а что это значит, решает буфер.
    pub fn pointer_down(&mut self, row: usize, col: usize, granularity: Granularity) {
        match granularity {
            Granularity::Char => {
                self.clear_selection();
                self.set_cursor(row, col);
                self.start_selection();
            }
            Granularity::Word => {
                self.select_word_at(row, col);
            }
            Granularity::Line => {
                self.select_line_at(row);
            }
        }
    }

    /// Протяжка мышью: тот же разряд, что у нажатия. После двойного клика выделение растёт
    /// по словам, после тройного — по строкам; иначе тянется по знакам, как обычно.
    pub fn pointer_drag(&mut self, row: usize, col: usize, granularity: Granularity) {
        match granularity {
            Granularity::Char => self.set_cursor(row, col),
            Granularity::Word => self.extend_to_word(row, col),
            Granularity::Line => self.extend_to_line(row),
        }
    }

    /// Двойной клик: слово (или разряд пунктуации, или пробелы) под `(row, col)` в выделение.
    /// Возвращает `false`, если выделять нечего — пустая строка под курсором.
    pub fn select_word_at(&mut self, row: usize, col: usize) -> bool {
        let row = row.min(self.lines.len().saturating_sub(1));
        let (start, end) = word_bounds(&self.lines[row], col);
        self.anchor = Some((row, start));
        self.row = row;
        self.col = end;
        self.has_selection()
    }

    /// Тройной клик: вся логическая строка от колонки `0`. Перевод строки входит в выделение,
    /// если строка не последняя, — так строку можно вырезать и вставить целиком.
    pub fn select_line_at(&mut self, row: usize) -> bool {
        let row = row.min(self.lines.len().saturating_sub(1));
        self.anchor = Some((row, 0));
        if row + 1 < self.lines.len() {
            self.row = row + 1;
            self.col = 0;
        } else {
            self.row = row;
            self.col = self.lines[row].chars().count();
        }
        self.has_selection()
    }

    /// Протяжка после двойного клика: якорь на месте слова, каретка — на краю разряда под
    /// курсором, ближайшем к якорю. Границы считаются от курсора, поэтому тянуть можно в обе
    /// стороны, не теряя уже выделенное.
    pub fn extend_to_word(&mut self, row: usize, col: usize) {
        let row = row.min(self.lines.len().saturating_sub(1));
        let (start, end) = word_bounds(&self.lines[row], col);
        let anchor = self.anchor.unwrap_or((self.row, self.col));
        if (row, start) < anchor {
            self.row = row;
            self.col = start;
        } else {
            self.row = row;
            self.col = end;
        }
    }

    /// Протяжка после тройного клика: строки целиком, включая перевод строки у всех, кроме
    /// последней. Тянем вверх — до начала строки, вниз — до начала следующей.
    pub fn extend_to_line(&mut self, row: usize) {
        let row = row.min(self.lines.len().saturating_sub(1));
        let anchor = self.anchor.unwrap_or((self.row, self.col));
        if (row, 0) < anchor {
            self.row = row;
            self.col = 0;
        } else if row + 1 < self.lines.len() {
            self.row = row + 1;
            self.col = 0;
        } else {
            self.row = row;
            self.col = self.lines[row].chars().count();
        }
    }

    /// `Ctrl+X`: убрать выделенное одной записью отмены.
    pub fn delete_selection(&mut self) -> bool {
        if !self.has_selection() {
            return false;
        }
        if self.selection_within_row() {
            self.snapshot_row(self.row);
        } else {
            self.snapshot();
        }
        self.remove_selection()
    }

    /// Снять выделенный кусок без своей записи отмены: вызывающий уже снял снимок.
    fn remove_selection(&mut self) -> bool {
        let Some(((start_row, start_col), (end_row, end_col))) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let start = self.byte_offset(start_row, start_col);
        let end = self.byte_offset(end_row, end_col);
        if start_row == end_row {
            self.lines[start_row].replace_range(start..end, "");
        } else {
            let head = self.lines[start_row][..start].to_string();
            let tail = self.lines[end_row][end..].to_string();
            self.lines
                .splice(start_row..=end_row, [format!("{head}{tail}")]);
        }
        self.row = start_row;
        self.col = start_col;
        self.anchor = None;
        self.touch();
        true
    }

    // правка

    /// Вставить текст в курсор. `\n` делит строку.
    pub fn insert(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        // Строка не разделится и выделение не выходит за неё — хватит её одной.
        if !text.contains('\n') && self.selection_within_row() {
            self.snapshot_row(self.row);
        } else {
            self.snapshot();
        }
        // Набор поверх выделения заменяет его — тот же текстовый редактор, что
        // и везде: одна запись отмены возвращает и удалённое, и набранное.
        self.remove_selection();
        let byte = self.byte_offset(self.row, self.col);
        let line = self.lines[self.row].clone();
        let head = &line[..byte];
        let tail = &line[byte..];
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            self.lines[self.row] = format!("{head}{first}{tail}");
            self.col += first.chars().count();
        } else {
            let mut new_lines = Vec::with_capacity(rest.len() + 1);
            new_lines.push(format!("{head}{first}"));
            for middle in &rest[..rest.len() - 1] {
                new_lines.push((*middle).to_string());
            }
            let last = rest[rest.len() - 1];
            new_lines.push(format!("{last}{tail}"));
            let added = new_lines.len() - 1;
            self.lines.splice(self.row..=self.row, new_lines);
            self.row += added;
            self.col = rest[rest.len() - 1].chars().count();
        }
        self.touch();
        true
    }

    /// Заменить все вхождения `old` на `new` (HEX-палитра и `Ctrl+H`); возвращает число замен.
    /// Одна запись отмены на всю пачку: человек нажал одно действие и ждёт одного `Ctrl+Z`.
    /// Каретка подтягивается к концу строки — иначе после замены она оказалась бы за текстом.
    pub fn replace_all(&mut self, old: &str, new: &str) -> usize {
        if old.is_empty() || old == new {
            return 0;
        }
        let replaced: usize = self.lines.iter().map(|line| line.matches(old).count()).sum();
        if replaced == 0 {
            return 0;
        }
        self.snapshot();
        for line in &mut self.lines {
            if line.contains(old) {
                *line = line.replace(old, new);
            }
        }
        self.clamp_col();
        self.touch();
        replaced
    }

    /// Замена по регулярному выражению, с `$1` в образце.
    ///
    /// Отдельно от [`replace_all`], а не флагом у неё: подстрока и выражение по-разному считают
    /// совпадения (`.` в подстроке — точка, в выражении — любой символ), и «одна функция, два
    /// смысла» — неоднозначность, которую это разделение убирает. Общее у них одно
    /// и главное: **одна правка — один снимок**, поэтому `Ctrl+Z` возвращает всю замену шагом.
    ///
    /// Число замен считается по тем же строкам, по которым потом меняется текст: «показали 12 —
    /// заменили 12». Образец разбирается движком (`$1`, `${name}`), а не подставляется вручную.
    pub fn replace_all_regex(&mut self, pattern: &regex::Regex, template: &str) -> usize {
        let mut replaced = 0usize;
        let mut next: Vec<String> = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            let count = pattern.find_iter(line).count();
            if count == 0 {
                next.push(line.clone());
                continue;
            }
            replaced += count;
            next.push(
                pattern
                    .replace_all(line, template)
                    .into_owned(),
            );
        }
        if replaced == 0 {
            return 0;
        }
        self.snapshot();
        self.lines = next;
        self.clamp_col();
        self.touch();
        replaced
    }

    /// Сколько раз выражение встретится — до правки, без изменения текста.
    ///
    /// Считается тем же обходом, что и [`replace_all_regex`]; расхождение между показанным и
    /// заменённым было бы худшим из возможных — человек подтверждает число, а получает другое.
    pub fn count_regex(&self, pattern: &regex::Regex) -> usize {
        self.lines.iter().map(|line| pattern.find_iter(line).count()).sum()
    }

    /// `Enter`: разделить строку в курсоре и сохранить отступ.
    /// Отступ прошлой строки переносится сам, а если строка открывает блок (`{`, `:`, `(`, `[`),
    /// добавляется ступенька. Строка без отступа даёт ровно `\n` — простое деление не изменилось.
    pub fn newline(&mut self) -> bool {
        let line = self.lines.get(self.row).cloned().unwrap_or_default();
        let indent: String = line.chars().take_while(|ch| *ch == ' ' || *ch == '\t').collect();
        let body = line.trim_end();
        let opens = matches!(body.chars().last(), Some('{' | ':' | '(' | '['));
        // Ступенька — только когда каретка в конце строки: иначе человек делит
        // фразу пополам и ждёт продолжение с отступом, а не новый блок.
        let at_end = self.col >= self.line_width();
        let mut text = String::from("\n");
        text.push_str(&indent);
        if opens && at_end {
            text.push_str(indent_unit(&indent));
        }
        self.insert(&text)
    }

    /// `Ctrl+→`: за словом, потом за пробелами — к началу следующего.
    pub fn move_word_right(&mut self) -> bool {
        let line: Vec<char> = self.line_chars(self.row);
        if self.col >= line.len() {
            return self.move_right();
        }
        let col = word_right_end(&line, self.col);
        if col == self.col {
            return self.move_right();
        }
        self.col = col;
        true
    }

    /// `Ctrl+←`: назад через пробелы и через слово — к его началу.
    pub fn move_word_left(&mut self) -> bool {
        if self.col == 0 {
            return self.move_left();
        }
        let line: Vec<char> = self.line_chars(self.row);
        let col = word_left_start(&line, self.col);
        if col == self.col {
            return false;
        }
        self.col = col;
        true
    }

    /// `Ctrl+Backspace`: снять слово слева от каретки (или выделение).
    pub fn delete_word_back(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        if self.col == 0 && self.row == 0 {
            return false;
        }
        if self.col == 0 {
            // Начало строки — склеиваем с предыдущей, как `Backspace`.
            return self.backspace();
        }
        let line: Vec<char> = self.line_chars(self.row);
        let mut col = word_left_start(&line, self.col);
        // Пробел перед словом уходит вместе с ним: иначе `Ctrl+Backspace`
        // оставлял бы висячий пробел, а второе нажатие — второй.
        while col > 0 && line[col - 1].is_whitespace() && line[col - 1] != '\t' {
            col -= 1;
        }
        if col == self.col {
            return false;
        }
        self.snapshot();
        let start = self.byte_offset(self.row, col);
        let end = self.byte_offset(self.row, self.col);
        self.lines[self.row].replace_range(start..end, "");
        self.col = col;
        self.touch();
        true
    }

    /// `Ctrl+Delete`: снять слово справа от каретки (или выделение).
    pub fn delete_word_forward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let line: Vec<char> = self.line_chars(self.row);
        if self.col >= line.len() {
            return self.delete_forward();
        }
        let col = word_right_end(&line, self.col);
        if col == self.col {
            return false;
        }
        self.snapshot();
        let start = self.byte_offset(self.row, self.col);
        let end = self.byte_offset(self.row, col);
        self.lines[self.row].replace_range(start..end, "");
        self.touch();
        true
    }

    fn line_chars(&self, row: usize) -> Vec<char> {
        self.lines.get(row).map(|line| line.chars().collect()).unwrap_or_default()
    }

    // строки

    /// `Ctrl+D`: та же строка ещё раз, каретка — на копии.
    pub fn duplicate_line(&mut self) -> bool {
        let Some(line) = self.lines.get(self.row).cloned() else {
            return false;
        };
        self.snapshot();
        self.lines.insert(self.row + 1, line);
        self.row += 1;
        self.touch();
        true
    }

    /// `Ctrl+Shift+K`: снять строку под кареткой (последнюю — очистить).
    pub fn delete_line(&mut self) -> bool {
        if self.lines.is_empty() {
            return false;
        }
        self.snapshot();
        if self.lines.len() == 1 {
            self.lines[0].clear();
            self.row = 0;
            self.col = 0;
            self.anchor = None;
            self.touch();
            return true;
        }
        self.lines.remove(self.row);
        if self.row >= self.lines.len() {
            self.row = self.lines.len() - 1;
        }
        self.clamp_col();
        self.anchor = None;
        self.touch();
        true
    }

    /// `Alt+↑`: строка меняется местами с верхней, каретка едет с ней.
    pub fn move_line_up(&mut self) -> bool {
        if self.row == 0 {
            return false;
        }
        self.snapshot();
        self.lines.swap(self.row, self.row - 1);
        self.row -= 1;
        self.clamp_col();
        self.touch();
        true
    }

    /// `Alt+↓`: строка меняется местами с нижней, каретка едет с ней.
    pub fn move_line_down(&mut self) -> bool {
        if self.row + 1 >= self.lines.len() {
            return false;
        }
        self.snapshot();
        self.lines.swap(self.row, self.row + 1);
        self.row += 1;
        self.clamp_col();
        self.touch();
        true
    }

    // преобразования и разметка

    /// Преобразование выделения (или всего файла, если ничего не выделено). Одна запись отмены на
    /// всё действие; журнал не теряется — снимок снимается до подмены текста.
    pub fn transform(&mut self, kind: crate::transform::Transform, comment: Option<crate::transform::Comment>) -> bool {
        let text = self.text();
        let (start, end, scope) = match self.selection() {
            Some(((sr, sc), (er, ec))) => {
                let start = self.byte_offset(sr, sc);
                let end = self.byte_offset(er, ec);
                (start, end, text[start..end].to_string())
            }
            None => (0, text.len(), text.clone()),
        };
        let Some(changed) = kind.apply(&scope, comment) else {
            return false;
        };
        self.replace_span(&text, start, end, &changed);
        true
    }

    /// Маркер Markdown: вокруг выделения или в начале строки.
    pub fn markdown(&mut self, mark: crate::markdown::MdMark) -> bool {
        if let Some(prefix) = mark.line_prefix() {
            return self.toggle_line_prefix(prefix);
        }
        if mark == crate::markdown::MdMark::Rule {
            let line = self.line(self.row).unwrap_or("").trim().to_string();
            let text = if line.is_empty() {
                "---".to_string()
            } else {
                "
---".to_string()
            };
            return self.insert(&text);
        }
        let Some((open, close)) = mark.wrap() else {
            return false;
        };
        match self.selected_text() {
            Some(selected) if !selected.is_empty() => {
                let wrapped = format!("{open}{selected}{close}");
                self.insert(&wrapped)
            }
            _ => {
                // Пусто под кареткой — ставим пару маркеров и встаём между ними,
                // чтобы человек писал внутри, а не разыскивал каретку.
                if !self.insert(&format!("{open}{close}")) {
                    return false;
                }
                let back = close.chars().count();
                self.col = self.col.saturating_sub(back);
                true
            }
        }
    }

    /// Поставить или снять префикс у строки (выделения — у всех его строк).
    fn toggle_line_prefix(&mut self, prefix: &str) -> bool {
        let rows: Vec<usize> = match self.selection() {
            Some(((sr, _), (er, _))) if sr != er => (sr..=er).collect(),
            _ => vec![self.row],
        };
        let all_prefixed = rows.iter().all(|row| {
            self.lines
                .get(*row)
                .map(|line| line.trim_start().starts_with(prefix))
                .unwrap_or(false)
        });
        // Сначала пересобираем строки: если ни одна не изменилась (пустые строки
        // префикс не получают), это не правка — без снапшота, dirty и touch.
        let mut rebuilt_lines: Vec<(usize, String)> = Vec::new();
        for row in &rows {
            let Some(line) = self.lines.get(*row).cloned() else {
                continue;
            };
            let indent = line.len() - line.trim_start().len();
            let body = line[indent..].to_string();
            let rebuilt = if all_prefixed {
                body.strip_prefix(prefix).unwrap_or(&body).to_string()
            } else if body.is_empty() {
                body
            } else {
                format!("{prefix}{body}")
            };
            rebuilt_lines.push((*row, format!("{}{rebuilt}", &line[..indent])));
        }
        if rebuilt_lines
            .iter()
            .all(|(row, new)| self.lines[*row] == *new)
        {
            return false;
        }
        self.snapshot();
        for (row, new) in rebuilt_lines {
            self.lines[row] = new;
        }
        // Каретка едет вместе со строкой: префикс встал — на его длину вправо,
        // снялся — на его длину влево.
        let width = prefix.chars().count();
        let col = if all_prefixed {
            self.col.saturating_sub(width)
        } else {
            self.col.saturating_add(width)
        };
        self.col = col.min(self.line_width());
        self.anchor = None;
        self.touch();
        true
    }

    /// Заменить байтовый кусок текста и поставить каретку в его начало.
    fn replace_span(&mut self, text: &str, start: usize, end: usize, changed: &str) {
        self.snapshot();
        let updated = format!("{}{}{}", &text[..start], changed, &text[end..]);
        self.lines = updated.split('\n').map(str::to_string).collect();
        self.anchor = None;
        self.touch();
        let (row, col) = position_at(&updated, start);
        self.set_cursor(row, col);
    }

    /// Все совпадения `query` как `(строка, колонка)`: регистр не важен («найти `todo`» находит
    /// `TODO`), колонка в символах, как `cursor()`. Границы берутся через `get`, поэтому
    /// `to_lowercase`, меняющий длину (`İ`, `ẞ`), не паникует на разрезе символа.
    pub fn find_matches(&self, query: &str) -> Vec<(usize, usize)> {
        crate::textwin::match_positions(&self.lines, query)
    }

    /// `Backspace`: символ слева; в начале строки — склейка с предыдущей.
    pub fn backspace(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let (row, col) = (self.row, self.col);
        if col == 0 {
            if row == 0 {
                return false;
            }
            self.snapshot();
            let line = self.lines.remove(row);
            let width = self.lines[row - 1].chars().count();
            self.lines[row - 1].push_str(&line);
            self.row = row - 1;
            self.col = width;
            self.touch();
            return true;
        }
        self.snapshot_row(row);
        let byte = self.byte_offset(row, col);
        let previous = self.lines[row][..byte]
            .chars()
            .next_back()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
        let line = &mut self.lines[row];
        line.replace_range(byte - previous..byte, "");
        self.col -= 1;
        self.touch();
        true
    }

    /// `Delete`: символ справа; в конце строки — склейка со следующей.
    pub fn delete_forward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let (row, col) = (self.row, self.col);
        let width = self.lines[row].chars().count();
        if col >= width {
            if row + 1 >= self.lines.len() {
                return false;
            }
            self.snapshot();
            let next = self.lines.remove(row + 1);
            self.lines[row].push_str(&next);
            self.touch();
            return true;
        }
        self.snapshot_row(row);
        let byte = self.byte_offset(row, col);
        let next = self.lines[row][byte..]
            .chars()
            .next()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
        self.lines[row].replace_range(byte..byte + next, "");
        self.touch();
        true
    }

    // движение

    pub fn move_up(&mut self, count: usize) -> bool {
        let target = self.row.saturating_sub(count);
        if target == self.row {
            return false;
        }
        self.row = target;
        self.clamp_col();
        true
    }

    pub fn move_down(&mut self, count: usize) -> bool {
        let target = (self.row + count).min(self.lines.len().saturating_sub(1));
        if target == self.row {
            return false;
        }
        self.row = target;
        self.clamp_col();
        true
    }

    pub fn move_left(&mut self) -> bool {
        if self.col > 0 {
            self.col -= 1;
            return true;
        }
        if self.row > 0 {
            self.row -= 1;
            self.col = self.line_width();
            return true;
        }
        false
    }

    pub fn move_right(&mut self) -> bool {
        if self.col < self.line_width() {
            self.col += 1;
            return true;
        }
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
            return true;
        }
        false
    }

    fn clamp_col(&mut self) {
        self.col = self.col.min(self.line_width());
    }

    /// `Home`: первый непробельный символ, а со второго нажатия — начало строки.
    /// Так ведёт себя блокнот и любой редактор кода: одно нажатие для текста (код с отступом),
    /// второе — для самой строки. На строке без отступа лишнего шага не появляется.
    pub fn home(&mut self) {
        let indent = self
            .lines
            .get(self.row)
            .map(|line| line.chars().take_while(|ch| *ch == ' ' || *ch == '\t').count())
            .unwrap_or(0);
        let indent = indent.min(self.line_width());
        self.col = if self.col == indent { 0 } else { indent };
    }

    pub fn end(&mut self) {
        self.col = self.line_width();
    }

    /// Начало/конец текста — `Ctrl+Home`/`Ctrl+End`.
    pub fn to_start(&mut self) {
        self.set_cursor(0, 0);
    }

    pub fn to_end(&mut self) {
        let last = self.lines.len().saturating_sub(1);
        self.set_cursor(last, usize::MAX);
    }

    /// Позиция в байтах — там, где её ждут слайсы.
    pub fn byte_offset(&self, row: usize, col: usize) -> usize {
        let Some(line) = self.lines.get(row) else {
            return 0;
        };
        line.char_indices()
            .nth(col)
            .map(|(index, _)| index)
            .unwrap_or(line.len())
    }

    // отмена

    /// Полный снимок: перед правкой, которая трогает много строк.
    fn snapshot(&mut self) {
        let snapshot = self.take_snapshot();
        push_snapshot(&mut self.undo, snapshot);
        self.redo.clear();
    }

    /// Снимок одной строки: перед правкой, которая её не делит и не склеивает. Строка копируется
    /// целиком (это дёшево), курсор и якорь — как у полного снимка, поэтому `Ctrl+Z` вернёт и их.
    fn snapshot_row(&mut self, row: usize) {
        let snapshot = self.row_snapshot(row);
        push_snapshot(&mut self.undo, snapshot);
        self.redo.clear();
    }

    /// Снимок текущего состояния целиком: он же станет шагом отмены (или повтора).
    fn take_snapshot(&self) -> Snapshot {
        Snapshot::Full {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
            anchor: self.anchor,
            revision: self.revision,
            bytes: self.byte_len(),
        }
    }

    fn row_snapshot(&self, row: usize) -> Snapshot {
        Snapshot::Row {
            row,
            line: self.lines.get(row).cloned().unwrap_or_default(),
            col: self.col,
            anchor: self.anchor,
            revision: self.revision,
        }
    }

    /// Выделение не выходит за текущую строку — значит правка её не разделит.
    fn selection_within_row(&self) -> bool {
        self.anchor.is_none_or(|(row, _)| row == self.row)
    }

    /// Вернуть состояние из снимка. Ревизия тоже возвращается: отмена до
    /// сохранённого состояния снова делает буфер чистым.
    fn restore(&mut self, snapshot: Snapshot) {
        match snapshot {
            Snapshot::Full {
                lines,
                row,
                col,
                anchor,
                revision,
                ..
            } => {
                self.lines = lines;
                self.row = row.min(self.lines.len().saturating_sub(1));
                self.col = col.min(self.line_width());
                self.anchor = anchor;
                self.revision = revision;
            }
            Snapshot::Row {
                row,
                line,
                col,
                anchor,
                revision,
            } => {
                // Строка была на месте, когда снимали: короче стать не могла.
                if let Some(slot) = self.lines.get_mut(row) {
                    *slot = line;
                }
                self.row = row.min(self.lines.len().saturating_sub(1));
                self.col = col.min(self.line_width());
                self.anchor = anchor;
                self.revision = revision;
            }
        }
    }

    /// Сколько байт занимает журнал отмены: по нему видно, что набор буквы
    /// стоит строки, а не всего файла.
    pub fn journal_bytes(&self) -> usize {
        self.undo.iter().map(Snapshot::bytes).sum()
    }

    /// Есть ли что отменять.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        // Обратный шаг для `Ctrl+Y` — той же крупности, что отменяемый: отмена
        // набора буквы не должна стоить копии всего файла.
        let current = match &previous {
            Snapshot::Row { row, .. } => self.row_snapshot(*row),
            Snapshot::Full { .. } => self.take_snapshot(),
        };
        push_snapshot(&mut self.redo, current);
        self.restore(previous);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let current = match &next {
            Snapshot::Row { row, .. } => self.row_snapshot(*row),
            Snapshot::Full { .. } => self.take_snapshot(),
        };
        push_snapshot(&mut self.undo, current);
        self.restore(next);
        true
    }

    // отступы и скобки (помощники первой версии)

    /// `Tab`: отступ в курсоре — ступенька из `unit`.
    pub fn indent(&mut self, unit: &str) -> bool {
        self.insert(unit)
    }

    /// `Shift+Tab`: убрать одну ступеньку слева от курсора.
    pub fn outdent(&mut self, tab_size: usize) -> bool {
        let width = self.line_width();
        if width == 0 {
            return false;
        }
        let cut = self.col.min(tab_size);
        if cut == 0 {
            return false;
        }
        // Снапшот — только когда снимать есть что: `snapshot_row` чистит redo,
        // и no-op обязан оставить оба стека как были.
        let start = self.byte_offset(self.row, 0);
        let end = self.byte_offset(self.row, cut);
        let removed_spaces = self.lines[self.row][start..end]
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .count();
        if removed_spaces == 0 {
            return false;
        }
        self.snapshot_row(self.row);
        let end = self.byte_offset(self.row, removed_spaces);
        self.lines[self.row].replace_range(start..end, "");
        self.col = self.col.saturating_sub(removed_spaces);
        self.touch();
        true
    }

    /// Блочный отступ по выделению — то же, что `Tab` по нескольким строкам. Выделение задано
    /// строками: окно держит его построчно, а `tn_core::indent` работает с байтовыми смещениями.
    pub fn indent_rows(&mut self, rows: Range<usize>, unit: &str) -> bool {
        let text = self.text();
        let range = self.text_range(rows);
        match indent::indent_lines(&text, range, unit) {
            Some(edit) => self.apply_block(&text, edit),
            None => false,
        }
    }

    pub fn outdent_rows(&mut self, rows: Range<usize>, tab_size: usize) -> bool {
        let text = self.text();
        let range = self.text_range(rows);
        match indent::outdent_lines(&text, range, tab_size) {
            Some(edit) => self.apply_block(&text, edit),
            None => false,
        }
    }

    fn text_range(&self, rows: Range<usize>) -> Range<usize> {
        let start_row = rows.start.min(self.lines.len().saturating_sub(1));
        let end_row = rows.end.min(self.lines.len());
        let start = self.line_start_offset(start_row);
        let end = if end_row >= self.lines.len() {
            self.text().len()
        } else {
            self.line_start_offset(end_row)
        };
        // `indent` расширяет выделение до полных строк, поэтому конец — последний
        // байт последней выбранной строки, а не начало следующей: иначе в блок
        // попадала бы лишняя строка.
        let end = if end > start { end - 1 } else { start };
        start..end
    }

    fn line_start_offset(&self, row: usize) -> usize {
        let mut offset = 0;
        for line in self.lines.iter().take(row.min(self.lines.len())) {
            offset += line.len() + 1;
        }
        offset
    }

    fn apply_block(&mut self, text: &str, edit: indent::BlockEdit) -> bool {
        self.snapshot();
        let mut updated = String::with_capacity(text.len() + edit.text.len());
        updated.push_str(&text[..edit.range.start]);
        updated.push_str(&edit.text);
        updated.push_str(&text[edit.range.end..]);
        self.lines = updated.split('\n').map(str::to_string).collect();
        let (anchor_row, anchor_col) = position_at(&updated, edit.selection.start);
        let (row, col) = position_at(&updated, edit.selection.end);
        self.anchor = (edit.selection.start < edit.selection.end).then_some((anchor_row, anchor_col));
        self.set_cursor(row, col);
        self.touch();
        true
    }

    /// `Ctrl+B`: перейти к парной скобке, если она рядом.
    pub fn jump_to_bracket(&mut self) -> bool {
        let line = self.lines[self.row].clone();
        let caret = self.byte_offset(self.row, self.col);
        let Some(found) = brackets::find_match(&line, caret) else {
            return false;
        };
        let target = if found.open.start == caret || found.open.end == caret {
            found.close.start
        } else {
            found.open.start
        };
        let col = line[..target].chars().count();
        self.col = col;
        true
    }
}

/// Перевести байтовое смещение в позицию каретки (строка, колонка в символах).
fn position_at(text: &str, offset: usize) -> (usize, usize) {
    let mut boundary = offset.min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary = boundary.saturating_sub(1);
    }
    let prefix = &text[..boundary];
    let row = prefix.bytes().filter(|byte| *byte == b'\n').count();
    let col = prefix.rsplit('\n').next().unwrap_or("").chars().count();
    (row, col)
}

/// Положить снимок в стопку журнала, соблюдая глубину и бюджет памяти. Снимок кладётся всегда —
/// даже если он один больше бюджета: иначе `Ctrl+Z` в очень большом файле не отменил бы ничего.
fn push_snapshot(stack: &mut Vec<Snapshot>, snapshot: Snapshot) {
    if stack.len() >= UNDO_LIMIT {
        stack.remove(0);
    }
    while !stack.is_empty() {
        let used: usize = stack.iter().map(Snapshot::bytes).sum();
        if used + snapshot.bytes() <= UNDO_BUDGET {
            break;
        }
        stack.remove(0);
    }
    stack.push(snapshot);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_entering_keep_the_text_in_one_piece() {
        let mut buffer = Buffer::from_text("alpha\nbeta");
        assert_eq!(buffer.line_count(), 2);
        assert!(buffer.insert("X"));
        assert_eq!(buffer.line(0), Some("Xalpha"));
        buffer.end();
        assert_eq!(buffer.cursor(), (0, 6));
        assert!(buffer.newline());
        assert_eq!(buffer.cursor(), (1, 0));
        assert_eq!(buffer.text(), "Xalpha\n\nbeta", "строка разделена в курсоре");
    }

    #[test]
    fn words_are_moved_and_removed_by_ctrl_arrows() {
        let mut buffer = Buffer::from_text("один два три");
        buffer.to_start();
        assert!(buffer.move_word_right());
        assert_eq!(buffer.cursor(), (0, 5), "за словом и пробелом");
        assert!(buffer.move_word_right());
        assert_eq!(buffer.cursor(), (0, 9));
        assert!(buffer.move_word_left());
        assert_eq!(buffer.cursor(), (0, 5));
        // Удаление слова слева снимает и пробел перед ним — привычка всех
        // редакторов: иначе после `Ctrl+Backspace` остаётся висячий пробел.
        let mut buffer = Buffer::from_text("один два");
        buffer.end();
        assert!(buffer.delete_word_back());
        assert_eq!(buffer.text(), "один");
        let mut buffer = Buffer::from_text("один два");
        buffer.to_start();
        assert!(buffer.delete_word_forward());
        assert_eq!(buffer.text(), "два", "слово справа и пробел за ним");
    }

    #[test]
    fn home_stops_at_the_first_non_space_and_then_at_the_margin() {
        let mut buffer = Buffer::from_text("    код");
        buffer.end();
        buffer.home();
        assert_eq!(buffer.cursor(), (0, 4), "первое нажатие — к тексту");
        buffer.home();
        assert_eq!(buffer.cursor(), (0, 0), "второе — к началу строки");
        // Строка без отступа: одно нажатие, и оно уже в начале.
        let mut buffer = Buffer::from_text("код");
        buffer.end();
        buffer.home();
        assert_eq!(buffer.cursor(), (0, 0));
    }

    #[test]
    fn enter_keeps_the_indent_and_opens_a_block() {
        let mut buffer = Buffer::from_text("    если {");
        buffer.end();
        assert!(buffer.newline());
        assert_eq!(buffer.text(), "    если {\n        ", "ступенька в блоке");
        // Строка без отступа и без блока — ровно перевод строки.
        let mut buffer = Buffer::from_text("one");
        buffer.end();
        assert!(buffer.newline());
        assert_eq!(buffer.text(), "one\n");
    }

    #[test]
    fn line_operations_touch_one_line_and_one_undo_step() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.set_cursor(1, 1);
        assert!(buffer.duplicate_line());
        assert_eq!(buffer.text(), "one\ntwo\ntwo\nthree");
        assert_eq!(buffer.cursor().0, 2, "каретка на копии");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "one\ntwo\nthree", "одна запись отмены");
        assert!(buffer.delete_line());
        assert_eq!(buffer.text(), "one\nthree");
        assert!(buffer.move_line_up());
        assert_eq!(buffer.text(), "three\none", "строка поехала с кареткой");
        assert_eq!(buffer.cursor().0, 0);
        assert!(!buffer.move_line_up(), "выше первой строки двигать некуда");
    }

    #[test]
    fn a_transform_of_the_whole_file_is_one_undo_step() {
        let mut buffer = Buffer::from_text("b\na\n");
        assert!(buffer.transform(
            crate::transform::Transform::Sort,
            None
        ));
        assert_eq!(buffer.text(), "a\nb\n");
        // Уже отсортировано — менять нечего, и это видно по ответу.
        assert!(!buffer.transform(crate::transform::Transform::Sort, None));
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "b\na\n", "журнал отмены цел");
    }

    #[test]
    fn noop_outdent_keeps_redo() {
        let mut buffer = Buffer::from_text("abc");
        buffer.end();
        assert!(buffer.insert("d"));
        assert!(buffer.undo());
        assert!(!buffer.outdent(4), "отступа нет — снимать нечего");
        assert!(buffer.redo(), "no-op Shift+Tab не теряет Redo");
        assert_eq!(buffer.text(), "abcd");
    }

    #[test]
    fn markdown_wraps_the_selection_and_prefixes_the_line() {
        use crate::markdown::MdMark;
        let mut buffer = Buffer::from_text("текст");
        buffer.set_cursor(0, 0);
        buffer.start_selection();
        buffer.set_cursor(0, 5);
        assert!(buffer.markdown(MdMark::Bold));
        assert_eq!(buffer.text(), "**текст**");
        // Пусто под кареткой: пара маркеров и каретка между ними.
        let mut buffer = Buffer::from_text("");
        assert!(buffer.markdown(MdMark::Italic));
        assert_eq!(buffer.text(), "**", "пустая пара маркеров");
        assert_eq!(buffer.cursor(), (0, 1), "каретка внутри маркеров");
        // Заголовок — префикс строки, повторное нажатие снимает его.
        let mut buffer = Buffer::from_text("  Заголовок");
        assert!(buffer.markdown(MdMark::Heading));
        assert_eq!(buffer.text(), "  # Заголовок", "отступ остался на месте");
        assert!(buffer.markdown(MdMark::Heading));
        assert_eq!(buffer.text(), "  Заголовок");
        // Разделитель встаёт отдельной строкой.
        let mut buffer = Buffer::from_text("текст");
        buffer.end();
        assert!(buffer.markdown(MdMark::Rule));
        assert_eq!(buffer.text(), "текст\n---");
    }

    #[test]
    fn markdown_prefix_on_empty_line_changes_nothing() {
        use crate::markdown::MdMark;
        let mut buffer = Buffer::from_text("");
        assert!(
            !buffer.markdown(MdMark::Heading),
            "пустая строка префикс не получает"
        );
        assert!(!buffer.is_dirty(), "неизменённый текст не грязный");
        assert!(!buffer.undo(), "пустого шага отмены нет");
    }

    #[test]
    fn backspace_at_line_start_joins_with_the_previous_line() {
        let mut buffer = Buffer::from_text("one\ntwo");
        buffer.set_cursor(1, 0);
        assert!(buffer.backspace());
        assert_eq!(buffer.text(), "onetwo");
        assert_eq!(buffer.cursor(), (0, 3));
        // В начале первой строки стирать нечего — и это видно по ответу.
        buffer.set_cursor(0, 0);
        assert!(!buffer.backspace());
    }

    #[test]
    fn delete_at_line_end_joins_with_the_next_line() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.set_cursor(0, 3);
        assert!(buffer.delete_forward());
        assert_eq!(buffer.text(), "onetwo\nthree");
        assert_eq!(buffer.cursor(), (0, 3));
    }

    #[test]
    fn a_column_is_counted_in_characters_not_bytes() {
        let mut buffer = Buffer::from_text("привет");
        buffer.end();
        assert_eq!(buffer.cursor(), (0, 6));
        buffer.set_cursor(0, 3);
        assert!(buffer.insert("!"));
        assert_eq!(buffer.line(0), Some("при!вет"), "буква не разрезана");
        assert!(buffer.backspace());
        assert_eq!(buffer.line(0), Some("привет"));
    }

    #[test]
    fn the_cursor_stays_inside_the_text() {
        let mut buffer = Buffer::from_text("short\nmuch longer line");
        buffer.set_cursor(1, 4);
        assert!(buffer.move_up(1));
        assert_eq!(buffer.cursor(), (0, 4));
        buffer.set_cursor(0, 5);
        assert!(buffer.move_down(1));
        assert_eq!(buffer.cursor(), (1, 5));
        buffer.to_end();
        assert_eq!(buffer.cursor(), (1, 16));
        assert!(!buffer.move_down(1), "ниже последней строки не уйти");
        buffer.to_start();
        assert_eq!(buffer.cursor(), (0, 0));
        assert!(!buffer.move_up(1));
    }

    #[test]
    fn undo_and_redo_return_exactly_what_was_there() {
        let mut buffer = Buffer::from_text("alpha");
        assert!(!buffer.is_dirty());
        buffer.end();
        assert!(buffer.insert("beta"));
        assert!(buffer.is_dirty());
        assert_eq!(buffer.text(), "alphabeta");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "alpha", "отмена вернула прежний текст");
        assert!(buffer.redo());
        assert_eq!(buffer.text(), "alphabeta");
        buffer.mark_saved();
        assert!(!buffer.is_dirty());
    }

    #[test]
    fn a_normal_file_keeps_all_two_hundred_undo_steps() {
        let mut buffer = Buffer::from_text("строка");
        buffer.end();
        for _ in 0..(UNDO_LIMIT + 50) {
            assert!(buffer.insert("x"));
        }
        let mut steps = 0;
        while buffer.undo() {
            steps += 1;
        }
        assert_eq!(steps, UNDO_LIMIT, "глубина отмены ограничена шагами, не байтами");
    }

    #[test]
    fn a_big_file_keeps_the_journal_within_the_memory_budget() {
        // 8 КБ строк × 1000 строк = 8 МБ: без бюджета 200 полных снимков — 1.6 ГБ.
        // Полный снимок берёт правка, которая делит строку (`Enter`), — на ней
        // бюджет и проверяется.
        let text = "0".repeat(8191) + "\n";
        let mut buffer = Buffer::from_text(&text.repeat(1000));
        let size = buffer.byte_len();
        buffer.set_cursor(500, 0);
        for _ in 0..50 {
            assert!(buffer.newline());
        }
        let mut steps = 0;
        while buffer.undo() {
            steps += 1;
        }
        let budget_steps = UNDO_BUDGET / size;
        assert!(steps >= 1, "хотя бы один шаг отмены остаётся");
        assert!(
            steps <= budget_steps + 1,
            "журнал большого файла ограничен бюджетом: шагов {steps}, по бюджету {budget_steps}"
        );
        // Каждый сохранённый в журнале `Enter` добавил строку — отменяем только их.
        let expected = 1000 + (50 - steps);
        assert_eq!(
            buffer.text().lines().count(),
            expected,
            "после {steps} отмен строк должно быть {expected}"
        );
    }

    #[test]
    fn typing_in_a_big_file_costs_a_line_not_the_whole_file() {
        // 8 МБ мелкими строками (как настоящий исходник): набор буквы не должен
        // копировать файл — только строку под кареткой.
        let line = "x".repeat(78) + "\n";
        let text: String = line.repeat(100_000);
        let mut buffer = Buffer::from_text(&text);
        buffer.set_cursor(500, 0);
        for _ in 0..50 {
            assert!(buffer.insert("x"));
        }
        assert!(
            buffer.journal_bytes() < 64 * 1024,
            "журнал набора в 8 МБ файле занял {} байт",
            buffer.journal_bytes()
        );
        // И каждая ступень отмены цела: 50 нажатий — 50 отмен.
        let mut steps = 0;
        while buffer.undo() {
            steps += 1;
        }
        assert_eq!(steps, 50, "построчные снимки не режут глубину отмены");
        assert_eq!(buffer.text(), text, "текст вернулся целиком");
    }

    #[test]
    fn undo_after_saving_is_not_a_change() {
        let mut buffer = Buffer::from_text("one");
        buffer.end();
        assert!(buffer.insert("+"));
        assert!(buffer.mark_saved());
        assert_eq!(buffer.text(), "one+");
        assert!(!buffer.is_dirty());
        // Ещё одна правка — вот она «несохранённая»; отмена возвращает ровно
        // то, что на диске, и «изменён» больше не врёт.
        assert!(buffer.insert("!"));
        assert!(buffer.is_dirty());
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "one+");
        assert!(!buffer.is_dirty(), "отмена до сохранённого — не правка");
        // А повтор снова отводит от сохранённого.
        assert!(buffer.redo());
        assert_eq!(buffer.text(), "one+!");
        assert!(buffer.is_dirty());
    }

    #[test]
    fn a_row_snapshot_is_restored_with_cursor_and_selection() {
        let mut buffer = Buffer::from_text("alpha\nbeta");
        buffer.set_cursor(1, 2);
        assert!(buffer.insert("X"));
        assert_eq!(buffer.line(1), Some("beXta"));
        assert!(buffer.undo());
        assert_eq!(buffer.line(1), Some("beta"));
        assert_eq!(buffer.cursor(), (1, 2), "каретка вернулась на место");
    }

    #[test]
    fn a_trailing_newline_survives_the_round_trip() {
        let text = "one\ntwo\n";
        let buffer = Buffer::from_text(text);
        assert_eq!(buffer.text(), text, "перевод строки в конце не теряется");
        assert_eq!(buffer.line_count(), 3, "пустая строка после перевода — строка");
    }

    #[test]
    fn a_block_indent_adds_one_step_to_every_row() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        assert!(buffer.indent_rows(0..2, "  "));
        assert_eq!(buffer.text(), "  one\n  two\nthree");
        assert!(buffer.outdent_rows(0..2, 2));
        assert_eq!(buffer.text(), "one\ntwo\nthree");
    }

    #[test]
    fn block_indent_keeps_undo_redo_and_saved_revision() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.end();
        assert!(buffer.insert("!"));
        assert!(buffer.mark_saved());
        let saved = buffer.text();

        assert!(buffer.indent_rows(0..2, "    "));
        assert!(buffer.is_dirty());
        assert!(buffer.undo(), "блочный отступ добавляет ровно один снимок");
        assert_eq!(buffer.text(), saved);
        assert!(!buffer.is_dirty(), "отмена возвращает сохранённую ревизию");
        assert!(buffer.redo());
        assert_eq!(buffer.text(), "    one!\n    two\nthree");
        assert!(buffer.is_dirty());
    }

    #[test]
    fn replace_span_keeps_saved_revision_across_undo() {
        let mut buffer = Buffer::from_text("one two");
        buffer.end();
        assert!(buffer.insert("!"));
        assert!(buffer.mark_saved());
        let saved = buffer.text();
        buffer.set_cursor(0, 0);
        buffer.start_selection();
        buffer.set_cursor(0, 3);

        assert!(buffer.transform(crate::transform::Transform::Upper, None));
        assert!(buffer.is_dirty());
        assert!(buffer.undo());
        assert_eq!(buffer.text(), saved);
        assert!(!buffer.is_dirty(), "отмена возвращает сохранённую ревизию");
        assert!(buffer.redo());
        assert_eq!(buffer.text(), "ONE two!");
    }

    #[test]
    fn a_bracket_jump_moves_the_caret_to_the_pair() {
        let mut buffer = Buffer::from_text("call(alpha, beta)");
        buffer.set_cursor(0, 5);
        assert!(buffer.jump_to_bracket());
        assert_eq!(buffer.cursor(), (0, 16));
        assert!(buffer.jump_to_bracket(), "и обратно");
        assert_eq!(buffer.cursor(), (0, 4), "каретка встаёт на саму скобку");
    }
    #[test]
    fn replace_all_changes_every_occurrence_and_undoes_as_one_step() {
        let mut buffer = Buffer::from_text("a #FF0000 b\n#FF0000 дважды\n");
        assert_eq!(buffer.replace_all("#FF0000", "#00FF00"), 2, "две замены");
        assert_eq!(buffer.text(), "a #00FF00 b\n#00FF00 дважды\n");
        assert!(buffer.is_dirty());
        assert!(buffer.undo(), "одна отмена на всю пачку");
        assert_eq!(buffer.text(), "a #FF0000 b\n#FF0000 дважды\n");
    }

    #[test]
    fn a_regex_replacement_counts_the_same_matches_it_then_replaces() {
        let mut buffer = Buffer::from_text("код 123-45 и 678-90\nбез номера\nещё 111-22\n");
        let pattern = regex::Regex::new(r"\d{3}-\d{2}").expect("выражение");

        // Число, показанное человеку до замены, — из того же обхода.
        assert_eq!(buffer.count_regex(&pattern), 3, "три номера до замены");
        assert_eq!(
            buffer.replace_all_regex(&pattern, "<$0>"),
            3,
            "заменено ровно столько, сколько показали"
        );
        assert_eq!(buffer.text(), "код <123-45> и <678-90>\nбез номера\nещё <111-22>\n");
        // И одна отмена возвращает всю пачку — как у подстроки.
        assert!(buffer.undo(), "одна отмена на всю замену");
        assert_eq!(buffer.text(), "код 123-45 и 678-90\nбез номера\nещё 111-22\n");
    }

    #[test]
    fn a_regex_replacement_can_use_the_captured_groups() {
        let mut buffer = Buffer::from_text("Иван Иванов\nПётр Петров\n");
        let pattern = regex::Regex::new(r"^(\w+) (\w+)$").expect("выражение");
        assert_eq!(buffer.replace_all_regex(&pattern, "$2 $1"), 2);
        assert_eq!(buffer.text(), "Иванов Иван\nПетров Пётр\n");
    }

    #[test]
    fn a_regex_with_no_matches_changes_nothing_and_leaves_no_undo_step() {
        let mut buffer = Buffer::from_text("ничего похожего\n");
        let pattern = regex::Regex::new(r"\d+").expect("выражение");
        assert_eq!(buffer.count_regex(&pattern), 0);
        assert_eq!(buffer.replace_all_regex(&pattern, "N"), 0);
        assert!(!buffer.is_dirty(), "нечего менять — файл не тронут");
        assert!(!buffer.undo(), "и отменять нечего");
    }

    /// Выделение — это якорь и каретка; текст считается по **символам**. Кириллица занимает два
    /// байта на букву: режь выделение байты, `Ctrl+C` на трёх буквах клал бы в буфер половину.
    #[test]
    fn the_selected_text_is_characters_not_bytes() {
        let mut buffer = Buffer::from_text("привет, мир\nвторая строка");
        buffer.set_cursor(0, 0);
        buffer.start_selection();
        buffer.set_cursor(0, 6);
        assert_eq!(buffer.selected_text().as_deref(), Some("привет"));
        assert_eq!(buffer.selected_chars(), 6);
        // Через конец строки: перевод строки входит в текст, как в буфере.
        buffer.set_cursor(1, 7);
        assert_eq!(buffer.selected_text().as_deref(), Some("привет, мир\nвторая "));
        // Якорь на месте: повторный `Shift` не сдвигает второй конец.
        buffer.start_selection();
        assert_eq!(buffer.selection(), Some(((0, 0), (1, 7))));
        buffer.clear_selection();
        assert!(!buffer.has_selection());
        assert_eq!(buffer.selected_text(), None);
    }

    /// Набор поверх выделения заменяет его, и `Ctrl+Z` возвращает и текст, и выделение.
    #[test]
    fn typing_over_a_selection_is_one_undo_step() {
        let mut buffer = Buffer::from_text("alpha beta\nsecond");
        buffer.set_cursor(0, 6);
        buffer.start_selection();
        buffer.set_cursor(0, 10);
        assert_eq!(buffer.selected_text().as_deref(), Some("beta"));
        assert!(buffer.insert("гамма"));
        assert_eq!(buffer.text(), "alpha гамма\nsecond");
        assert_eq!(buffer.cursor(), (0, 11), "каретка за вставленным");
        assert!(buffer.undo(), "одна отмена на замену");
        assert_eq!(buffer.text(), "alpha beta\nsecond");
        assert_eq!(
            buffer.selection(),
            Some(((0, 6), (0, 10))),
            "выделение вернулось вместе с текстом"
        );
    }

    /// `Backspace` по выделению убирает весь кусок, а не одну букву.
    #[test]
    fn backspace_and_delete_take_the_whole_selection() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree");
        buffer.select_all();
        assert_eq!(buffer.selected_text().as_deref(), Some("one\ntwo\nthree"));
        assert!(buffer.backspace());
        assert_eq!(buffer.text(), "");
        assert_eq!(buffer.cursor(), (0, 0));
        assert!(!buffer.has_selection(), "после удаления выделения нет");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "one\ntwo\nthree");

        let mut buffer = Buffer::from_text("keep\ndrop");
        buffer.set_cursor(0, 0);
        buffer.start_selection();
        buffer.set_cursor(1, 4);
        assert!(buffer.delete_forward(), "`Delete` тоже берёт выделение");
        assert_eq!(buffer.text(), "");
        assert!(!buffer.delete_forward(), "уже нечего");
    }

    /// Копирование без выделения — не «пустой буфер», а отсутствие текста. Человек решил:
    /// `Ctrl+C`/`Ctrl+X` без выделения отвечают `nothing-selected`, поэтому модель отличает
    /// «выделено ничего» от «выделена пустая строка».
    #[test]
    fn an_empty_selection_is_no_selection_at_all() {
        let mut buffer = Buffer::from_text("text");
        buffer.start_selection();
        assert!(!buffer.has_selection(), "якорь на каретке — не выделение");
        assert_eq!(buffer.selected_text(), None);
        buffer.set_cursor(0, 4);
        assert!(buffer.has_selection());
        buffer.set_cursor(0, 0);
        assert!(!buffer.has_selection(), "вернулись к якорю — выделения нет");
    }

    #[test]
    fn replace_all_does_nothing_when_there_is_nothing_to_replace() {
        let mut buffer = Buffer::from_text("нет цвета\n");
        assert_eq!(buffer.replace_all("#FF0000", "#00FF00"), 0);
        assert!(!buffer.can_undo(), "пустая замена не пишет журнал");
        assert_eq!(buffer.replace_all("", "x"), 0);
        assert_eq!(buffer.replace_all("нет", "нет"), 0);
    }

    // выделение мышью: один, два и три клика

    #[test]
    fn a_double_click_takes_the_word_under_the_pointer() {
        // Латиница, кириллица и цифры — одно слово: разряд знака, а не алфавит.
        assert_eq!(word_bounds("git commit -m fix", 5), (4, 10), "слово `commit`");
        assert_eq!(word_bounds("строка вторая", 3), (0, 6), "кириллица");
        assert_eq!(word_bounds("value_1 = 2", 2), (0, 7), "подчёркивание — часть слова");
        // Пунктуация — свой разряд: двойной клик по `-` берёт ровно дефис.
        assert_eq!(word_bounds("git commit -m fix", 11), (11, 12), "дефис");
        // Пробелы — тоже разряд: так выделяется отступ, а не соседнее слово.
        assert_eq!(word_bounds("a   b", 2), (1, 4), "пробелы");
    }

    #[test]
    fn a_double_click_past_the_end_of_a_line_stays_in_the_line() {
        // Клик за концом строки не выдумывает слово и не паникует: берётся последний разряд.
        assert_eq!(word_bounds("abc", 99), (0, 3));
        assert_eq!(word_bounds("", 0), (0, 0), "пустая строка");
        assert_eq!(word_bounds("   ", 2), (0, 3), "строка из пробелов");
        let mut buffer = Buffer::from_text("one\ntwo\n");
        buffer.select_word_at(0, 100);
        assert_eq!(buffer.selected_text().as_deref(), Some("one"));
        assert!(!buffer.select_word_at(2, 0), "пустая строка — не выделение");
    }

    #[test]
    fn a_triple_click_takes_the_whole_logical_line() {
        let mut buffer = Buffer::from_text("первая\nвторая\nтретья");
        assert!(buffer.select_line_at(1));
        assert_eq!(buffer.selection(), Some(((1, 0), (2, 0))));
        assert_eq!(
            buffer.selected_text().as_deref(),
            Some("вторая\n"),
            "перевод строки входит: строку вырезают целиком"
        );
        // Последняя строка перевода не имеет — выделение до конца строки.
        assert!(buffer.select_line_at(2));
        assert_eq!(buffer.selection(), Some(((2, 0), (2, 6))));
        assert_eq!(buffer.selected_text().as_deref(), Some("третья"));
    }

    #[test]
    fn a_drag_after_a_double_click_grows_by_words() {
        let mut buffer = Buffer::from_text("alpha beta gamma\n");
        buffer.pointer_down(0, 7, Granularity::Word);
        assert_eq!(buffer.selected_text().as_deref(), Some("beta"));
        buffer.pointer_drag(0, 13, Granularity::Word);
        assert_eq!(
            buffer.selected_text().as_deref(),
            Some("beta gamma"),
            "протяжка прибавляет слово, а не знак"
        );
        // Назад — выделение снова сужается до целого слова, а не скачет через якорь.
        buffer.pointer_drag(0, 1, Granularity::Word);
        assert_eq!(
            buffer.selection(),
            Some(((0, 0), (0, 6))),
            "alpha и пробел: якорь стоит на начале прошлого слова"
        );
    }

    #[test]
    fn a_drag_after_a_triple_click_grows_by_lines() {
        let mut buffer = Buffer::from_text("one\ntwo\nthree\nfour");
        buffer.pointer_down(1, 2, Granularity::Line);
        assert_eq!(buffer.selected_text().as_deref(), Some("two\n"));
        buffer.pointer_drag(3, 1, Granularity::Line);
        assert_eq!(
            buffer.selected_text().as_deref(),
            Some("two\nthree\nfour"),
            "тянем вниз — строки целиком, последняя без перевода"
        );
        buffer.pointer_drag(0, 1, Granularity::Line);
        assert_eq!(
            buffer.selected_text().as_deref(),
            Some("one\n"),
            "вверх от якоря — до начала первой строки"
        );
    }

    #[test]
    fn a_single_click_drops_the_old_selection_and_puts_the_anchor() {
        let mut buffer = Buffer::from_text("alpha beta\n");
        buffer.select_word_at(0, 1);
        assert!(buffer.has_selection());
        buffer.pointer_down(0, 3, Granularity::Char);
        assert_eq!(buffer.cursor(), (0, 3));
        assert!(!buffer.has_selection(), "клик снимает прошлое выделение");
        assert_eq!(buffer.anchor(), Some((0, 3)), "и ставит якорь для протяжки");
    }

    #[test]
    fn click_counts_become_text_granularity() {
        assert_eq!(Granularity::from_clicks(1), Granularity::Char);
        assert_eq!(Granularity::from_clicks(2), Granularity::Word);
        assert_eq!(Granularity::from_clicks(3), Granularity::Line);
        assert_eq!(
            Granularity::from_clicks(9),
            Granularity::Line,
            "четыре и больше — та же строка: считать дальше нечего"
        );
    }

}
