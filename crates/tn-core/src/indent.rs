//! Блочные отступы: `Tab`/`Shift+Tab` по выделенным строкам.
//! Правка — один непрерывный диапазон, чтобы в редакторе ушла одна операция `replace` и одна запись
//! undo; чистые функции живут здесь, вьюха только применяет результат. `BlockEdit::range` —
//! **заменяемый** кусок исходного текста: всегда `text[range] → text`.

use std::ops::Range;

/// Готовая замена блока строк.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockEdit {
    /// Диапазон исходного текста, который заменяется целиком.
    pub range: Range<usize>,
    /// Новый текст блока.
    pub text: String,
    /// Выделение после замены в координатах исходного документа.
    pub selection: Range<usize>,
}

/// Добавляет `unit` в начало каждой непустой строки, затронутой выделением. Пустое выделение не
/// разворачивается в строку: для курсора вьюха вставляет отступ по позиции табуляции. `None` — менять нечего.
pub fn indent_lines(text: &str, selection: Range<usize>, unit: &str) -> Option<BlockEdit> {
    let block = block_range(text, &selection)?;
    if unit.is_empty() || selection.is_empty() {
        return None;
    }

    let mut out = String::with_capacity(block.len() + unit.len());
    let mut insertions = Vec::new();
    let mut consumed = 0;
    for line in text[block.clone()].split_inclusive('\n') {
        let content_len = line.strip_suffix('\n').map_or(line.len(), str::len);
        if content_len > 0 {
            insertions.push(block.start + consumed);
            out.push_str(unit);
        }
        out.push_str(line);
        consumed += line.len();
    }
    if insertions.is_empty() {
        return None;
    }

    let start = selection.start + shift_for(selection.start, &insertions, unit.len());
    let end = selection.end + shift_for(selection.end, &insertions, unit.len());
    Some(BlockEdit {
        selection: start..end,
        range: block.start..block.end,
        text: out,
    })
}

/// Убирает один уровень отступа у каждой строки, затронутой выделением: перед строкой удаляется один
/// `\t` или до `tab_size` пробелов. Пустое выделение сдвигает строку под курсором.
pub fn outdent_lines(text: &str, selection: Range<usize>, tab_size: usize) -> Option<BlockEdit> {
    let block = block_range(text, &selection)?;
    if tab_size == 0 {
        return None;
    }

    let mut out = String::with_capacity(block.len());
    let mut removals = Vec::new();
    let mut consumed = 0;
    for line in text[block.clone()].split_inclusive('\n') {
        let content_len = line.strip_suffix('\n').map_or(line.len(), str::len);
        let content = &line[..content_len];
        let remove = if content.starts_with('\t') {
            1
        } else {
            (content.len() - content.trim_start_matches(' ').len()).min(tab_size)
        }
        .min(content.len());
        if remove > 0 {
            let start = block.start + consumed;
            removals.push(start..start + remove);
        }
        out.push_str(&line[remove..]);
        consumed += line.len();
    }
    if removals.is_empty() {
        return None;
    }

    Some(BlockEdit {
        selection: map_removed(selection.start, &removals)..map_removed(selection.end, &removals),
        range: block.start..block.end,
        text: out,
    })
}

/// Полные строки, которые затрагивает выделение.
fn block_range(text: &str, selection: &Range<usize>) -> Option<Range<usize>> {
    if selection.start > selection.end
        || selection.end > text.len()
        || !text.is_char_boundary(selection.start)
        || !text.is_char_boundary(selection.end)
    {
        return None;
    }
    let start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let end = text[selection.end..]
        .find('\n')
        .map_or(text.len(), |index| selection.end + index + 1);
    Some(start..end)
}

/// Сдвиг позиции после вставок перед ней.
fn shift_for(position: usize, insertions: &[usize], unit_len: usize) -> usize {
    insertions
        .iter()
        .filter(|start| **start <= position)
        .count()
        * unit_len
}

/// Позиция после удалённых диапазонов; попавшая внутрь позиция сжимается к началу.
fn map_removed(position: usize, removals: &[Range<usize>]) -> usize {
    let mut removed = 0;
    for removal in removals {
        if position <= removal.start {
            break;
        }
        if position < removal.end {
            return removal.start - removed;
        }
        removed += removal.end - removal.start;
    }
    position - removed
}

/// Шаг отступа правки `F4`: `Tab` вставляет столько пробелов, `Shift+Tab` срезает столько же.
/// Одно число на модель и на направляющие вложенности (`FM-49`), чтобы они не расходились.
pub const TAB_SIZE: usize = 4;

/// Уровень вложенности строки по её ведущим пробелам: таб и `tab_size` пробелов — шаг.
/// Считает модель, а не окно: направляющие в `F4` и отступы в правке должны совпадать
/// (`FM-49`).
pub fn depth(line: &str, tab_size: usize) -> usize {
    let step = tab_size.max(1);
    let mut spaces = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => spaces += 1,
            '\t' => spaces += step,
            _ => break,
        }
    }
    spaces / step
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indents_only_the_touched_lines() {
        let text = "one\ntwo\nthree\nfour";
        let edit = indent_lines(text, 5..10, "    ").expect("block edit");
        assert_eq!(edit.text, "    two\n    three\n");
        assert_eq!(edit.range, 4..14, "заменяемый кусок исходного текста");
        assert_eq!(&text[5..10], "wo\nth");
        assert_eq!(edit.selection, 9..18);
    }

    #[test]
    fn skips_blank_lines_when_indenting() {
        let text = "a\n\nb";
        let edit = indent_lines(text, 0..4, "\t").expect("block edit");
        assert_eq!(edit.text, "\ta\n\n\tb");
    }

    #[test]
    fn outdents_tabs_and_up_to_a_tab_stop_of_spaces() {
        let text = "\tone\n    two\n  three";
        let edit = outdent_lines(text, 0..text.len(), 4).expect("block edit");
        assert_eq!(edit.text, "one\ntwo\nthree");
    }

    #[test]
    fn outdenting_a_clean_line_changes_nothing() {
        assert!(outdent_lines("one\ntwo", 0..3, 4).is_none());
    }

    #[test]
    fn depth_counts_tabs_and_groups_of_spaces() {
        assert_eq!(depth("", 4), 0);
        assert_eq!(depth("foo", 4), 0);
        assert_eq!(depth("    foo", 4), 1);
        assert_eq!(depth("\tfoo", 4), 1);
        assert_eq!(depth("\t\t  foo", 4), 2);
        assert_eq!(depth("      foo", 4), 1);
    }
}
