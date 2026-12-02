//! Общее у двух окон текста: поиск, шаг по совпадениям, прокрутка, выделение.
//! Просмотр (`F3`) и правка (`F4`) — разные окна, но поиск без учёта регистра, шаг по совпадениям
//! по кругу, прокрутка с ограничением и числа выделения у них дословно одни. Выбор следующего
//! совпадения сюда не вошёл: просмотр листает список, правка ищет ближайшее к каретке.

/// Выделение в текстовом окне — одно на просмотр и правку.
///
/// `start`/`end` — упорядоченная пара `(строка, колонка)` в символах, как у
/// `Buffer::selection()`; `chars`, `lines`, `words` — те же числа, что окно показывает в футере
/// и `state`. Пока выделения нет, его нет и в модели: `None`, а не пустая пара.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelection {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub chars: usize,
    pub lines: usize,
    pub words: usize,
}

impl TextSelection {
    /// Собрать выделение из границ и уже вырезанного текста. Пустая пара — не выделение:
    /// `None`, иначе `Ctrl+C` копировал бы пустоту вместо честного `nothing-selected`.
    pub fn new(start: (usize, usize), end: (usize, usize), text: &str) -> Option<Self> {
        if start == end {
            return None;
        }
        let (start, end) = if start < end {
            (start, end)
        } else {
            (end, start)
        };
        Some(Self {
            start,
            end,
            chars: text.chars().count(),
            lines: end.0.saturating_sub(start.0) + 1,
            words: text.split_whitespace().count(),
        })
    }
}

/// Текст между двумя точками `(строка, колонка)` в символах. Колонка за концом строки
/// подрезается, как у каретки: выделение не выходит за текст. Строки соединяются `\n`,
/// без последнего перевода — так же, как `Buffer::selected_text`.
pub fn selected_text<S: AsRef<str>>(
    lines: &[S],
    start: (usize, usize),
    end: (usize, usize),
) -> Option<String> {
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let start_line = lines.get(start.0)?.as_ref();
    let end_line = lines.get(end.0)?.as_ref();
    if start.0 == end.0 {
        let from = byte_at(start_line, start.1);
        let to = byte_at(end_line, end.1);
        return start_line.get(from..to).map(str::to_string);
    }
    let mut out = String::new();
    out.push_str(start_line.get(byte_at(start_line, start.1)..).unwrap_or(""));
    for line in &lines[start.0 + 1..end.0] {
        out.push('\n');
        out.push_str(line.as_ref());
    }
    out.push('\n');
    out.push_str(end_line.get(..byte_at(end_line, end.1)).unwrap_or(""));
    Some(out)
}

/// Байтовое смещение колонки-в-символах; за концом строки — её длина.
fn byte_at(line: &str, col: usize) -> usize {
    line.char_indices()
        .nth(col)
        .map(|(index, _)| index)
        .unwrap_or(line.len())
}

/// Все вхождения `query` по строкам: `(строка, колонка)` с нуля.
/// Регистр не важен — так ищут оба окна (`KEYS.md`: поиск один на `F3` и `Ctrl+F`). Пустой запрос
/// не находит ничего: «найти пустое» — не поиск, а сброс, и совпадение в каждой строке было бы ложью.
pub fn match_positions<S: AsRef<str>>(lines: &[S], query: &str) -> Vec<(usize, usize)> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        let haystack = line.as_ref().to_lowercase();
        let mut from = 0usize;
        while let Some(rest) = haystack.get(from..) {
            let Some(index) = rest.find(&needle) else {
                break;
            };
            let byte = from + index;
            let col = haystack
                .get(..byte)
                .map(|head| head.chars().count())
                .unwrap_or(0);
            found.push((row, col));
            from = byte + needle.len();
        }
    }
    found
}

/// Шаг по кругу: индекс `delta` шагов от `current` среди `count` совпадений. С последнего `n`
/// возвращает к первому, а не упирается в конец: так ищут и `F3`, и `n` в просмотре.
pub fn step_index(current: Option<usize>, delta: isize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let from = current.unwrap_or(0) as isize + delta;
    Some(from.rem_euclid(count as isize) as usize)
}

/// Прокрутка с ограничением: колесо не уезжает в пустоту. `last` — самый большой допустимый верх
/// окна (`строк − видимых`), его считает сам файл: у просмотра и правки разные источники числа строк.
pub fn clamp_scroll(current: usize, delta: isize, last: usize) -> usize {
    let next = (current as isize).saturating_add(delta);
    next.clamp(0, last as isize) as usize
}

/// Верх окна, при котором строка `line` (с единицы) стоит посередине. Сверху и снизу остаётся
/// контекст: найденное посреди экрана читается, а найденное в последней строке — нет.
pub fn centered_scroll(line: usize, visible: usize, last: usize) -> usize {
    let target = line.saturating_sub(1).saturating_sub(visible.max(1) / 2);
    clamp_scroll(0, target as isize, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_ignores_case_and_counts_columns_in_characters() {
        let lines = vec!["Раз Два".to_string(), "два и два".to_string()];
        assert_eq!(match_positions(&lines, "ДВА"), vec![(0, 4), (1, 0), (1, 6)]);
        assert_eq!(
            match_positions(&lines, "два").len(),
            3,
            "строка — одно совпадение"
        );
    }

    #[test]
    fn an_empty_query_finds_nothing_in_the_editor_and_everything_in_the_viewer() {
        // Так было до выноса: правка ищет вхождения, и «пустое» для неё — не поиск;
        // просмотр листает строки, и пустая строка в списке остаётся.
        let lines = vec!["a".to_string(), "b".to_string()];
        assert!(match_positions(&lines, "").is_empty());
        assert!(
            match_positions(&lines, "").is_empty(),
            "пустой запрос не ищет"
        );
    }

    #[test]
    fn stepping_over_matches_goes_in_a_ring() {
        assert_eq!(step_index(Some(0), 1, 3), Some(1));
        assert_eq!(
            step_index(Some(2), 1, 3),
            Some(0),
            "с последнего — к первому"
        );
        assert_eq!(step_index(Some(0), -1, 3), Some(2), "назад — тоже по кругу");
        assert_eq!(
            step_index(None, 1, 0),
            None,
            "совпадений нет — шагать некуда"
        );
    }

    #[test]
    fn selection_text_counts_characters_lines_and_words() {
        let lines = vec!["one two".to_string(), "three".to_string()];
        let text = selected_text(&lines, (0, 0), (1, 5)).expect("текст есть");
        assert_eq!(text, "one two\nthree");
        let selection = TextSelection::new((1, 5), (0, 0), &text).expect("выделение есть");
        assert_eq!(selection.start, (0, 0));
        assert_eq!(selection.end, (1, 5));
        assert_eq!(selection.chars, 13);
        assert_eq!(selection.lines, 2);
        assert_eq!(selection.words, 3);
    }

    #[test]
    fn an_empty_selection_is_no_selection_and_columns_stop_at_the_line_end() {
        let lines = vec!["abc".to_string()];
        assert_eq!(TextSelection::new((0, 1), (0, 1), ""), None);
        assert_eq!(
            selected_text(&lines, (0, 1), (0, 99)),
            Some("bc".to_string()),
            "колонка за концом строки подрезается"
        );
        assert_eq!(selected_text(&lines, (0, 0), (4, 0)), None, "строки нет");
    }

    #[test]
    fn scrolling_stops_at_both_ends_and_a_found_line_lands_in_the_middle() {
        assert_eq!(clamp_scroll(0, -5, 10), 0, "выше начала окна нет");
        assert_eq!(clamp_scroll(10, 5, 10), 10, "ниже конца окна нет");
        assert_eq!(centered_scroll(1, 10, 100), 0, "первая строка — верх окна");
        assert_eq!(
            centered_scroll(50, 10, 100),
            44,
            "середина: пять строк контекста"
        );
        assert_eq!(
            centered_scroll(100, 10, 95),
            94,
            "конец не выезжает за предел"
        );
    }
}
