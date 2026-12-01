//! Буфер редактора: строки, курсор в символах, отмена.
//!
//! Модель без ввода-вывода и без GPUI: файл читает и пишет `tn-fs`
//! (`textfile`: кодировка, концы строк, атомарная запись), а здесь живёт только
//! текст и позиция. Поэтому правка проверяется тестами без окна и без диска.
//!
//! Три правила, которые держат редактор честным:
//!
//! - **Колонка считается в символах**, не в байтах: иначе стрелка разваливала бы
//!   кириллицу и эмодзи на полуслове.
//! - **Перевод строки — граница строки**, а не символ внутри неё: `Enter` делит
//!   строку, `Backspace` в начале строки склеивает с предыдущей.
//! - **Отмена — снимки**, а не обратные операции: правка человека непредсказуема,
//!   а снимок строк всегда возвращает ровно то, что было.

use std::ops::Range;

use crate::brackets;
use crate::indent;

/// Сколько шагов отмены помним. Дальше — старые забываются: журнал не должен
/// расти вместе с рабочим днём.
pub const UNDO_LIMIT: usize = 200;

/// Что было до правки.
#[derive(Clone, Debug)]
struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

/// Текст, который правит человек.
#[derive(Clone, Debug)]
pub struct Buffer {
    lines: Vec<String>,
    row: usize,
    /// Позиция в строке **в символах**.
    col: usize,
    dirty: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Buffer {
    /// Буфер из текста с `\n` в качестве перевода строки.
    ///
    /// Пустой файл — одна пустая строка: курсору нужно место, а `line_count`
    /// у пустого файла в редакторах равно единице.
    pub fn from_text(text: &str) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            lines,
            row: 0,
            col: 0,
            dirty: false,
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
        self.dirty
    }

    /// Файл записан: изменения больше не «несохранённые».
    pub fn mark_saved(&mut self) -> bool {
        let was = self.dirty;
        self.dirty = false;
        was
    }

    /// Изменилось то, что живёт не в строках: кодировка, концы строк.
    /// Текст тот же, но файл на диске уже не совпадает с буфером.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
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

    // ---- правка -------------------------------------------------------

    /// Вставить текст в курсор. `\n` делит строку.
    pub fn insert(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        self.snapshot();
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
        self.dirty = true;
        true
    }

    /// `Enter`: разделить строку в курсоре.
    /// Заменить все вхождения `old` на `new` (HEX-палитра редактора).
    ///
    /// Возвращает число замен. Одна запись в журнал отмены на всю пачку: человек
    /// нажал одно действие в палитре и ждёт одного `Ctrl+Z`.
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
        self.dirty = true;
        replaced
    }

    pub fn newline(&mut self) -> bool {
        self.insert("\n")
    }

    /// `Backspace`: символ слева; в начале строки — склейка с предыдущей.
    pub fn backspace(&mut self) -> bool {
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
            self.dirty = true;
            return true;
        }
        self.snapshot();
        let byte = self.byte_offset(row, col);
        let previous = self.lines[row][..byte]
            .chars()
            .next_back()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
        let line = &mut self.lines[row];
        line.replace_range(byte - previous..byte, "");
        self.col -= 1;
        self.dirty = true;
        true
    }

    /// `Delete`: символ справа; в конце строки — склейка со следующей.
    pub fn delete_forward(&mut self) -> bool {
        let (row, col) = (self.row, self.col);
        let width = self.lines[row].chars().count();
        if col >= width {
            if row + 1 >= self.lines.len() {
                return false;
            }
            self.snapshot();
            let next = self.lines.remove(row + 1);
            self.lines[row].push_str(&next);
            self.dirty = true;
            return true;
        }
        self.snapshot();
        let byte = self.byte_offset(row, col);
        let next = self.lines[row][byte..]
            .chars()
            .next()
            .map(|ch| ch.len_utf8())
            .unwrap_or(1);
        self.lines[row].replace_range(byte..byte + next, "");
        self.dirty = true;
        true
    }

    // ---- движение -----------------------------------------------------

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

    pub fn home(&mut self) {
        self.col = 0;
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

    // ---- отмена -------------------------------------------------------

    fn snapshot(&mut self) {
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
        self.redo.clear();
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
        self.redo.push(Snapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
        self.lines = previous.lines;
        self.row = previous.row.min(self.lines.len().saturating_sub(1));
        self.col = previous.col;
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
        self.lines = next.lines;
        self.row = next.row.min(self.lines.len().saturating_sub(1));
        self.col = next.col;
        self.dirty = true;
        true
    }

    // ---- отступы и скобки (помощники первой версии) --------------------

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
        self.snapshot();
        let start = self.byte_offset(self.row, 0);
        let end = self.byte_offset(self.row, cut);
        let removed_spaces = self.lines[self.row][start..end]
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .count();
        if removed_spaces == 0 {
            self.undo.pop();
            return false;
        }
        let end = self.byte_offset(self.row, removed_spaces);
        self.lines[self.row].replace_range(start..end, "");
        self.col = self.col.saturating_sub(removed_spaces);
        self.dirty = true;
        true
    }

    /// Блочный отступ по выделению — то же, что `Tab` по нескольким строкам.
    ///
    /// Выделение здесь задано строками: редактор окна держит его построчно,
    /// а `tn_core::indent` работает с байтовыми смещениями текста.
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
        let (row, col) = (self.row, self.col);
        let mut updated = String::with_capacity(text.len() + edit.text.len());
        updated.push_str(&text[..edit.range.start]);
        updated.push_str(&edit.text);
        updated.push_str(&text[edit.range.end..]);
        *self = Buffer::from_text(&updated);
        // Блочная правка не меняет число строк, поэтому курсор возвращается
        // на ту же строку, а колонка сдвигается на длину ступеньки.
        self.set_cursor(row, col + edit.text.lines().next().map_or(0, |line| {
            line.len().saturating_sub(self.line(row).map_or(0, str::len))
        }));
        self.dirty = true;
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
    fn replace_all_does_nothing_when_there_is_nothing_to_replace() {
        let mut buffer = Buffer::from_text("нет цвета\n");
        assert_eq!(buffer.replace_all("#FF0000", "#00FF00"), 0);
        assert!(!buffer.can_undo(), "пустая замена не пишет журнал");
        assert_eq!(buffer.replace_all("", "x"), 0);
        assert_eq!(buffer.replace_all("нет", "нет"), 0);
    }

}
