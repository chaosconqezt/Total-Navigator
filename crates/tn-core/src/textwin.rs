//! Общее у двух окон текста: поиск, шаг по совпадениям, прокрутка.
//! Просмотр (`F3`) и правка (`F4`) — разные окна, но поиск без учёта регистра, шаг по совпадениям
//! по кругу и прокрутка с ограничением у них дословно одни. Выбор следующего совпадения сюда не
//! вошёл: просмотр листает список, правка ищет ближайшее к каретке.

/// Сложить строку по ширине окна: куски по `cols` знаков.
///
/// Перенос — состояние **строк**, а не окна: и `view`, и `frame`, и окно показывают один
/// и тот же материал, посчитанный здесь. Пустая строка — один пустой кусок: иначе строка исчезла бы
/// из окна, и высота поехала бы. `cols` меньше единицы считается единицей — иначе деление на ноль
/// и бесконечный цикл.
pub fn fold(line: &str, cols: usize) -> Vec<String> {
    fold_limited(line, cols, usize::MAX)
}

/// То же, но не дальше `limit` фрагментов: окну нужны только видимые строки,
/// а одна очень длинная строка иначе материализовалась бы целиком.
pub fn fold_limited(line: &str, cols: usize, limit: usize) -> Vec<String> {
    let cols = cols.max(1);
    if line.is_empty() {
        return vec![String::new()];
    }
    if limit == 0 {
        return Vec::new();
    }
    let take = limit.saturating_mul(cols);
    let chars: Vec<char> = line.chars().take(take).collect();
    let mut out = Vec::with_capacity(chars.len().div_ceil(cols));
    for chunk in chars.chunks(cols) {
        out.push(chunk.iter().collect());
    }
    out
}

/// Сдвинуть строку по горизонтали: срезать первые `skip` знаков. Шире строки — пусто: окно
/// за краем текста ничего не выдумывает.
pub fn shift(line: &str, skip: usize) -> String {
    if skip == 0 {
        return line.to_string();
    }
    line.chars().skip(skip).collect()
}

/// Все вхождения `query` по строкам: `(строка, колонка)` с нуля.
/// Регистр не важен — так ищут оба окна (`KEYS.md`: поиск один на `F3` и `Ctrl+F`). Пустой запрос
/// не находит ничего: «найти пустое» — не поиск, а сброс, и совпадение в каждой строке было бы ложью.
pub fn match_positions<S: AsRef<str>>(lines: &[S], query: &str) -> Vec<(usize, usize)> {
    match_positions_iter(lines.iter().map(|line| line.as_ref()), query)
}

/// То же по итератору строк: вызывающий отдаёт строки по одной (рендер показанного
/// текста), и весь документ в память второй раз не собирается.
pub fn match_positions_iter<S: AsRef<str>>(
    lines: impl Iterator<Item = S>,
    query: &str,
) -> Vec<(usize, usize)> {
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (row, line) in lines.enumerate() {
        let mut haystack = String::new();
        // Lowercase may expand one source scalar into several (for example, U+0130).
        // Keep a byte-to-source-column map so match offsets never become columns in
        // the transformed string.
        let mut source_column_at_byte = Vec::new();
        for (column, ch) in line.as_ref().chars().enumerate() {
            let lowered: String = ch.to_lowercase().collect();
            source_column_at_byte.resize(source_column_at_byte.len() + lowered.len(), column);
            haystack.push_str(&lowered);
        }
        let mut from = 0usize;
        while let Some(rest) = haystack.get(from..) {
            let Some(index) = rest.find(&needle) else {
                break;
            };
            let byte = from + index;
            let Some(&column) = source_column_at_byte.get(byte) else {
                break;
            };
            found.push((row, column));
            from = byte + needle.len();
        }
    }
    found
}

/// Все вхождения регулярного выражения по строкам: `(строка, колонка)` с нуля.
///
/// Колонка считается **по символам источника**, а не по байтам совпадения: `regex` говорит
/// байтовыми смещениями, а каретка окна живёт в символах. Байт → символ переводится по той же
/// строке, в которой нашли, поэтому кириллица не сдвигает подсветку.
pub fn match_positions_regex<S: AsRef<str>>(
    lines: &[S],
    pattern: &regex::Regex,
) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        let text = line.as_ref();
        for hit in pattern.find_iter(text) {
            let column = text[..hit.start()].chars().count();
            found.push((row, column));
        }
    }
    found
}

/// Сколько знаков слова показывать в подписи футера: длинный путь или слово не должны
/// выдавливать остальное из нижней строки.
pub const WORD_SHOWN_CHARS: usize = 24;
/// Длиннее этого — уже не слово, а выделенный кусок: подсвечивать все его вхождения
/// в файле значит подсвечивать половину текста.
pub const WORD_MAX_CHARS: usize = 64;

/// Слово из выделения: пробелы по краям срезаются, внутри пробельных знаков быть не должно.
/// `None` — выделен кусок текста, а не слово.
pub fn selected_word(text: &str) -> Option<&str> {
    let word = text.trim();
    if word.is_empty() || word.chars().count() > WORD_MAX_CHARS {
        return None;
    }
    if word.chars().any(char::is_whitespace) {
        return None;
    }
    Some(word)
}

/// Подпись счётчика вхождений для футера: `слово foo: 3`.
pub fn word_label(word: &str, count: usize) -> String {
    let mut shown: String = word.chars().take(WORD_SHOWN_CHARS).collect();
    if word.chars().count() > WORD_SHOWN_CHARS {
        shown.push('…');
    }
    format!("слово {shown}: {count}")
}

/// Байтовое смещение пары `(строка, колонка)` в тексте, собранном из строк через `\n`.
/// Нужно мостику «каретка модели → смещение для `brackets::find_match`».
pub fn byte_offset<S: AsRef<str>>(lines: &[S], row: usize, col: usize) -> usize {
    let mut offset = 0usize;
    for line in lines.iter().take(row.min(lines.len())) {
        offset += line.as_ref().len() + 1;
    }
    lines
        .get(row)
        .map(|line| {
            let text = line.as_ref();
            offset
                + text
                    .char_indices()
                    .nth(col)
                    .map(|(byte, _)| byte)
                    .unwrap_or(text.len())
        })
        .unwrap_or(offset)
}

/// Обратный ход: байтовое смещение → `(строка, колонка)` в знаках, с нуля.
/// Смещение за концом текста подрезается по последней строке.
pub fn char_position(text: &str, byte: usize) -> (usize, usize) {
    let head = text.get(..byte.min(text.len())).unwrap_or_default();
    let row = head.matches('\n').count();
    let col = head
        .rsplit('\n')
        .next()
        .map(|tail| tail.chars().count())
        .unwrap_or(0);
    (row, col)
}

/// Строки для рисок на треке полосы: из вхождений `(строка, колонка)` берутся строки,
/// без повторов и по возрастанию. Своей арифметики у окна нет — оно рисует это.
pub fn track_lines(matches: &[(usize, usize)]) -> Vec<usize> {
    let mut lines: Vec<usize> = matches.iter().map(|(row, _)| *row).collect();
    lines.sort_unstable();
    lines.dedup();
    lines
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

/// Верх окна по доле хода ползунка. Координаты вне полосы прижимаются к краям;
/// NaN и бесконечность не являются координатой мыши и не меняют положение.
pub fn scroll_for_fraction(total: usize, visible: usize, fraction: f64) -> Option<usize> {
    if !fraction.is_finite() {
        return None;
    }
    let last = total.saturating_sub(visible.max(1));
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction == 1.0 {
        return Some(last);
    }
    Some(((last as f64 * fraction).round() as usize).min(last))
}

/// Геометрия ползунка внутри измеренного трека, в пикселях от его верхнего края.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollTrack {
    pub thumb_top: f64,
    pub thumb_height: f64,
    pub travel: f64,
}

impl ScrollTrack {
    /// Минимальный ползунок остаётся видимым, но не больше самого трека.
    pub fn new(height: f64, total: usize, visible: usize, scroll: usize) -> Option<Self> {
        if !height.is_finite() || height <= 0.0 {
            return None;
        }
        let total = total.max(1);
        let visible = visible.clamp(1, total);
        let thumb_height =
            (height * visible as f64 / total as f64).clamp(24.0_f64.min(height), height);
        let travel = (height - thumb_height).max(0.0);
        let last = total - visible;
        let fraction = if last == 0 {
            0.0
        } else {
            scroll.min(last) as f64 / last as f64
        };
        Some(Self {
            thumb_top: travel * fraction,
            thumb_height,
            travel,
        })
    }

    /// Место захвата: внутри ползунка сохраняет смещение; клик по треку центрирует его.
    pub fn grab_offset(&self, y: f64) -> Option<f64> {
        if !y.is_finite() || self.travel <= 0.0 {
            return None;
        }
        Some(if y >= self.thumb_top && y <= self.thumb_top + self.thumb_height {
            y - self.thumb_top
        } else {
            self.thumb_height / 2.0
        })
    }

    /// Доля хода ползунка от координаты указателя и места захвата.
    pub fn fraction(&self, y: f64, grab_offset: f64) -> Option<f64> {
        if !y.is_finite() || !grab_offset.is_finite() || self.travel <= 0.0 {
            return None;
        }
        Some(((y - grab_offset) / self.travel).clamp(0.0, 1.0))
    }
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
    fn a_selection_becomes_a_word_only_when_it_is_one() {
        assert_eq!(selected_word("  foo  "), Some("foo"));
        assert_eq!(selected_word("foo bar"), None);
        assert_eq!(selected_word("   "), None);
        let long = "x".repeat(WORD_MAX_CHARS + 1);
        assert_eq!(selected_word(&long), None);
    }

    #[test]
    fn the_word_label_counts_and_cuts_long_words() {
        assert_eq!(word_label("foo", 3), "слово foo: 3");
        let long = "y".repeat(WORD_SHOWN_CHARS + 5);
        let label = word_label(&long, 1);
        assert!(label.ends_with("…: 1"), "{label}");
    }

    #[test]
    fn offsets_and_positions_are_inverse() {
        let lines = vec!["abc".to_string(), "привет".to_string(), String::new()];
        assert_eq!(byte_offset(&lines, 0, 1), 1);
        assert_eq!(byte_offset(&lines, 1, 0), 4);
        assert_eq!(byte_offset(&lines, 1, 6), 4 + "привет".len());
        assert_eq!(byte_offset(&lines, 2, 0), 4 + "привет".len() + 1);
        let text = "abc\nпривет\n";
        assert_eq!(char_position(text, 4), (1, 0));
        assert_eq!(char_position(text, 4 + "при".len()), (1, 3));
        assert_eq!(char_position(text, 10_000), (2, 0));
    }

    #[test]
    fn track_lines_are_unique_and_ordered() {
        assert_eq!(track_lines(&[(3, 0), (1, 2), (3, 7), (0, 1)]), vec![0, 1, 3]);
        assert!(track_lines(&[]).is_empty());
    }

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
    fn a_regex_finds_positions_by_characters_even_in_cyrillic() {
        let lines = vec!["код 12 и 345".to_string(), "345 в начале".to_string()];
        let pattern = regex::Regex::new(r"\d{3}").expect("выражение");
        // `345` в первой строке — девятая колонка по символам (а по байтам была бы двенадцатой:
        // каждая кириллическая буква — два байта). Подсветка обязана стоять на символе.
        assert_eq!(
            match_positions_regex(&lines, &pattern),
            vec![(0, 9), (1, 0)],
            "колонка в символах источника, а не в байтах совпадения"
        );
    }

    #[test]
    fn lowercase_expansion_maps_match_offsets_to_original_columns() {
        let lines = ["aİb"];
        assert_eq!(match_positions(&lines, "\u{0307}"), vec![(0, 1)]);
        assert_eq!(match_positions(&lines, "i\u{0307}"), vec![(0, 1)]);
    }

    #[test]
    fn an_empty_query_finds_nothing_in_the_editor_and_everything_in_the_viewer() {
        // Так было до выноса: правка ищет вхождения, и «пустое» для неё — не поиск;
        // просмотр листает строки, и пустая строка в списке остаётся.
        let lines = vec!["a".to_string(), "b".to_string()];
        assert!(match_positions(&lines, "").is_empty());
        assert!(match_positions(&lines, "").is_empty(), "пустой запрос не ищет");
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
    fn track_fraction_places_the_window_inside_the_bounds() {
        assert_eq!(scroll_for_fraction(100, 10, 0.0), Some(0));
        assert_eq!(scroll_for_fraction(100, 10, 0.5), Some(45));
        assert_eq!(scroll_for_fraction(100, 10, 1.0), Some(90));
        assert_eq!(scroll_for_fraction(100, 10, -2.0), Some(0));
        assert_eq!(scroll_for_fraction(100, 10, 4.0), Some(90));
        assert_eq!(scroll_for_fraction(4, 10, 0.5), Some(0));
        assert_eq!(scroll_for_fraction(0, 0, 0.5), Some(0));
        assert_eq!(
            scroll_for_fraction(usize::MAX, 1, 1.0),
            Some(usize::MAX - 1)
        );
        assert_eq!(scroll_for_fraction(100, 10, f64::NAN), None);
        assert_eq!(scroll_for_fraction(100, 10, f64::INFINITY), None);
    }

    #[test]
    fn measured_track_preserves_the_grab_point_and_clamps_outside() {
        let track = ScrollTrack::new(100.0, 100, 10, 45).expect("полоса");
        assert_eq!(track.thumb_height, 24.0);
        assert_eq!(track.travel, 76.0);
        assert_eq!(track.thumb_top, 38.0);
        let grab = track.grab_offset(43.0).expect("захват");
        assert_eq!(grab, 5.0);
        assert_eq!(track.fraction(43.0, grab), Some(0.5));
        assert_eq!(track.fraction(-100.0, grab), Some(0.0));
        assert_eq!(track.fraction(200.0, grab), Some(1.0));
        assert_eq!(track.grab_offset(90.0), Some(12.0));
        assert_eq!(track.fraction(90.0, 12.0), Some(1.0));
        assert_eq!(track.grab_offset(f64::NAN), None);
        assert_eq!(track.fraction(f64::INFINITY, grab), None);
        assert_eq!(ScrollTrack::new(0.0, 100, 10, 0), None);
        let short = ScrollTrack::new(10.0, 100, 10, 0).expect("короткая полоса");
        assert_eq!(short.thumb_height, 10.0);
        assert_eq!(short.grab_offset(5.0), None);
        let fits = ScrollTrack::new(100.0, 2, 10, 0).expect("полоса");
        assert_eq!(fits.travel, 0.0);
        assert_eq!(fits.fraction(50.0, 0.0), None);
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

// Снимок шапки и футера: один на два окна (`F4-19`)

/// Чьё это окно. Шапка и футер считаются одним кодом, а различия видны только в хвосте
/// действий: у правки — `F2 записать`, у просмотра — `Esc закрыть`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    Viewer,
    Editor,
}

impl TextKind {
    pub fn id(self) -> &'static str {
        match self {
            TextKind::Viewer => "viewer",
            TextKind::Editor => "editor",
        }
    }

    /// Хвост футера — единственное, чем окна отличаются: что человек может сделать дальше.
    pub fn actions(self) -> &'static str {
        match self {
            TextKind::Viewer => "Esc закрыть",
            TextKind::Editor => "F2 записать · Esc закрыть",
        }
    }
}

/// Бумага окна текста: фон, независимый от темы ОС.
///
/// В TC такой настройки нет — там фон окна задаётся цветами Lister в конфиге. У нас три
/// положения и клавиша по кругу: `System` — как всё окно программы (тема ОС), `Dark`/`Light` —
/// бумага из семейных документов темы, чтобы длинный текст читался при любом оформлении системы.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextPaper {
    /// Фон главного окна: тема ОС. Умолчание — окно не должно отличаться от программы.
    #[default]
    System,
    Dark,
    Light,
}

impl TextPaper {
    pub const ALL: [TextPaper; 3] = [TextPaper::System, TextPaper::Dark, TextPaper::Light];

    pub fn id(self) -> &'static str {
        match self {
            TextPaper::System => "system",
            TextPaper::Dark => "dark",
            TextPaper::Light => "light",
        }
    }

    /// Подпись для шапки окна и пункта меню.
    pub fn label(self) -> &'static str {
        match self {
            TextPaper::System => "как система",
            TextPaper::Dark => "тёмная",
            TextPaper::Light => "светлая",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|paper| paper.id() == text)
    }

    /// Следующая по кругу: `System → Dark → Light → System` (`Ctrl+Shift+P`).
    pub fn next(self) -> Self {
        match self {
            TextPaper::System => TextPaper::Dark,
            TextPaper::Dark => TextPaper::Light,
            TextPaper::Light => TextPaper::System,
        }
    }
}

/// Заголовки окна правки: несохранённый буфер и внешнее изменение — разные факты.
/// Маркер `•` живёт и в шапке окна, и в заголовке ОС; внешнее изменение только в шапке.
pub fn editor_window_titles(name: &str, dirty: bool, external: bool) -> (String, String) {
    let name = if dirty { format!("• {name}") } else { name.to_string() };
    let header = if external { format!("{name} · изменён на диске") } else { name.clone() };
    (header, format!("{name} — Total Navigator — правка"))
}

#[cfg(test)]
mod editor_window_title_tests {
    use super::editor_window_titles;

    #[test]
    fn unsaved_and_external_changes_are_distinct_in_both_titles() {
        assert_eq!(editor_window_titles("заметки.txt", false, false),
            ("заметки.txt".to_string(), "заметки.txt — Total Navigator — правка".to_string()));
        assert_eq!(editor_window_titles("заметки.txt", true, false),
            ("• заметки.txt".to_string(), "• заметки.txt — Total Navigator — правка".to_string()));
        assert_eq!(editor_window_titles("заметки.txt", true, true),
            ("• заметки.txt · изменён на диске".to_string(), "• заметки.txt — Total Navigator — правка".to_string()));
        assert_eq!(editor_window_titles("заметки.txt", false, true),
            ("заметки.txt · изменён на диске".to_string(), "заметки.txt — Total Navigator — правка".to_string()));
    }
}

/// Выделение в тексте: две точки в символах (не в байтах) и сколько это строк и слов.
/// Заполняет тот, кто владеет выделением; до его кода снимок отдаёт `None`.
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

/// Снимок шапки и футера окна текста: то, что окно и протокол обязаны называть одинаково —
/// иначе ответы расходятся. Считает модель (`Shell::text_header(kind)`), а окно и `state`
/// только печатают снимок.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextHeader {
    /// Путь, а у справки — её название: то, что человек видит первым.
    pub name: String,
    /// Справка вместо файла: `markdown` / `keys`. `None` — обычный файл.
    pub builtin: Option<&'static str>,
    /// Подпись картинки (`PNG 200×100`), если в окне картинка.
    pub image: Option<String>,
    /// Строк прочитано (у усечённого — прочитанная часть).
    pub lines: usize,
    /// Строк в файле целиком; `None` — файл прочитан не весь, и целого числа никто не знает.
    pub lines_total: Option<usize>,
    pub bytes: u64,
    pub encoding: &'static str,
    /// `true` — кодировку выбрал определитель, а не человек.
    pub encoding_auto: bool,
    /// `LF` | `CRLF` | `mixed` — так же, как в `state`.
    pub line_ending: &'static str,
    /// Вид показа: `auto`, `text`, `binary`, `hex`, `image`, `html`.
    pub mode: &'static str,
    /// Файл размечен (Markdown): у правки всегда `false` — она показывает исходник.
    pub markup: bool,
    /// Показан исходник разметки, а не её вид (`Ctrl+Shift+M`).
    pub raw: bool,
    /// Файл разбирается как двоичный (hex или «двоичный» вид).
    pub binary: bool,
    pub dirty: bool,
    pub truncated: bool,
    pub read_only: bool,
    /// Файл изменён снаружи (правка) или на диске (просмотр).
    pub external_change: bool,
    pub zoom: u16,
    pub wrap: bool,
    /// Показ невидимых символов (`·`, `→`, `¶`).
    pub specials: bool,
    /// Место в файле с единицы: у правки — строка каретки, у просмотра — верх окна.
    pub row: usize,
    /// Колонка каретки; у просмотра её нет.
    pub col: Option<usize>,
    pub matches: usize,
    pub current: Option<usize>,
    pub hit: Option<usize>,
    /// Статистика документа (`12 строк · 40 слов`); у правки её не считают.
    pub stats: Option<String>,
    pub selection: Option<TextSelection>,
}

impl TextHeader {
    /// Сколько строк называть: у усечённого файла — «прочитано из», а не выдавать часть за целое.
    pub fn lines_label(&self) -> String {
        match self.lines_total {
            Some(total) if total == self.lines => format!("{} строк", self.lines),
            Some(total) => format!("{} из {} строк", self.lines, total),
            None => format!("{} строк прочитано", self.lines),
        }
    }

    /// Шапка окна: имя, размер, кодировка, концы строк, вид и режимы — одним порядком у обоих окон.
    pub fn title(&self) -> String {
        if self.builtin.is_some() {
            let mut title = self.name.clone();
            if let Some(stats) = self.stats.as_ref() {
                title.push_str(&format!(" · {stats}"));
            }
            // Справка — не файл: кодировки и концов строк у неё нет.
            return title;
        }
        if let Some(image) = self.image.as_ref() {
            return format!(
                "{} — {} · {}",
                self.name,
                image,
                crate::units::size_text(self.bytes)
            );
        }
        let mut title = format!(
            "{} — {}, {}, {}",
            self.name,
            self.lines_label(),
            crate::units::size_text(self.bytes),
            self.encoding
        );
        if !self.binary {
            title.push_str(", ");
            title.push_str(self.line_ending_label());
        }
        if self.binary {
            title.push_str(&format!(" · {}", self.mode_label()));
        }
        if self.markup && !self.raw {
            title.push_str(" · разметка");
        }
        if let (Some(current), Some(hit)) = (self.current, self.hit) {
            title.push_str(&format!(
                " · найдено {current}/{} в строке {hit}",
                self.matches
            ));
        }
        if self.dirty {
            title.push_str(" · изменён");
        }
        if self.read_only && !self.truncated {
            title.push_str(" · только чтение");
        }
        if self.truncated {
            title.push_str(" · открыто начало, только чтение");
        }
        if self.external_change {
            title.push_str(" · изменён на диске");
        }
        title
    }

    /// Футер окна: место, режим файла, хвост действий. `extra` — то, что есть только у окна
    /// (проверка правки, статистика просмотра, сведения о картинке).
    pub fn footer(&self, kind: TextKind, extra: &str) -> String {
        let mut footer = format!("-- {}", self.place());
        let mut facts = Vec::new();
        if self.builtin.is_none() && self.image.is_none() {
            facts.push(self.encoding.to_string());
            if !self.binary {
                facts.push(self.line_ending_label().to_string());
            } else {
                facts.push(self.mode_label().to_string());
            }
            facts.push(crate::units::size_text(self.bytes));
        }
        if self.markup && !self.raw {
            facts.push("разметка".to_string());
        }
        if self.dirty {
            facts.push("изменён".to_string());
        }
        if self.read_only && !self.truncated {
            facts.push("только чтение".to_string());
        }
        if self.truncated {
            facts.push("показано начало".to_string());
        }
        if self.external_change {
            facts.push("изменён на диске".to_string());
        }
        if !facts.is_empty() {
            footer.push_str(&format!(" · {}", facts.join(" · ")));
        }
        if !extra.is_empty() {
            footer.push_str(&format!(" · {extra}"));
        }
        // Хвост действий — единственное, чем окна отличаются; у справки `Esc` не
        // закрывает окно, а возвращает файл, который под ней лежал.
        let tail = match kind {
            TextKind::Viewer if self.builtin.is_some() => "Esc — назад",
            other => other.actions(),
        };
        footer.push_str(&format!(" · {tail}"));
        footer
    }

    /// Место в файле: где человек стоит. Поиск важнее позиции — он и есть ответ «где я».
    pub fn place(&self) -> String {
        match (self.current, self.hit) {
            (Some(current), Some(hit)) if self.matches > 0 => format!(
                "найдено {current}/{} · строка {hit} из {}",
                self.matches,
                self.lines.max(1)
            ),
            // Каретка правки называет и колонку (с единицы, как номер строки),
            // у просмотра её нет: там листают, а не печатают.
            _ => match self.col {
                Some(col) => format!(
                    "строка {} из {} · колонка {}",
                    self.row,
                    self.lines.max(1),
                    col + 1
                ),
                None => format!("строка {} из {}", self.row, self.lines.max(1)),
            },
        }
    }

    /// Подпись концов строк: `CRLF+LF` у смешанного файла, иначе метка стиля.
    pub fn line_ending_label(&self) -> &'static str {
        match self.line_ending {
            "mixed" => "CRLF+LF",
            other => other,
        }
    }

    /// Подпись вида показа: `auto` не называется — в шапке он не несёт новости.
    pub fn mode_label(&self) -> &'static str {
        match self.mode {
            "auto" => "hex",
            other => other,
        }
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    fn header() -> TextHeader {
        TextHeader {
            name: "/tmp/note.md".to_string(),
            lines: 12,
            lines_total: Some(12),
            bytes: 4096,
            encoding: "UTF-8",
            encoding_auto: true,
            line_ending: "LF",
            mode: "auto",
            markup: true,
            row: 3,
            ..TextHeader::default()
        }
    }

    /// Шапка называет одно и то же у обоих окон: имя, строки, размер, кодировку, концы строк.
    #[test]
    fn the_header_names_the_file_the_same_way_for_both_windows() {
        let title = header().title();
        assert!(title.starts_with("/tmp/note.md — 12 строк, 4 Кб, UTF-8, LF"), "{title}");
        assert!(title.contains("· разметка"), "{title}");

        // Исходник разметки — не разметка: подпись исчезает, файл остаётся размеченным.
        let mut raw = header();
        raw.raw = true;
        assert!(!raw.title().contains("разметка"), "{}", raw.title());

        // Усечённый файл не выдаёт часть за целое и говорит, почему правка не идёт.
        let mut cut = header();
        cut.lines = 100;
        cut.lines_total = None;
        cut.truncated = true;
        let title = cut.title();
        assert!(title.contains("100 строк прочитано"), "{title}");
        assert!(title.contains("открыто начало, только чтение"), "{title}");
    }

    /// Футер называет место, режим и хвост действий; хвост — единственное, чем окна разные.
    #[test]
    fn the_footer_is_one_rule_with_a_different_tail() {
        let mut header = header();
        header.markup = false;
        header.dirty = true;
        header.col = Some(4);
        let editor = header.footer(TextKind::Editor, "JSON: ошибок нет");
        assert!(editor.starts_with("-- строка 3 из 12 · колонка 5"), "{editor}");
        assert!(editor.contains("UTF-8 · LF · 4 Кб · изменён"), "{editor}");
        assert!(editor.contains("JSON: ошибок нет"), "{editor}");
        assert!(editor.ends_with("F2 записать · Esc закрыть"), "{editor}");

        let viewer = header.footer(TextKind::Viewer, "");
        assert!(viewer.ends_with("Esc закрыть"), "{viewer}");
        assert!(!viewer.contains("F2 записать"), "{viewer}");

        // Поиск важнее позиции: он и есть ответ «где я».
        header.matches = 4;
        header.current = Some(2);
        header.hit = Some(7);
        assert!(header.place().starts_with("найдено 2/4 · строка 7 из 12"), "{}", header.place());

        // Справка: `Esc` не закрывает окно, а возвращает файл под ней.
        let mut sheet = header;
        sheet.builtin = Some("markdown");
        assert!(sheet
            .footer(TextKind::Viewer, "строк: 3 · слов: 9")
            .ends_with("Esc — назад"));
    }
}

#[cfg(test)]
mod fold_tests {
    use super::{fold, shift};

    /// строка ломается по ширине окна, и ни один знак не теряется.
    #[test]
    fn a_long_line_is_folded_by_the_width_of_the_window() {
        assert_eq!(fold("abcdefg", 3), vec!["abc", "def", "g"]);
        assert_eq!(fold("abc", 3), vec!["abc"]);
        assert_eq!(fold("", 3), vec![""], "пустая строка остаётся строкой");
        assert_eq!(
            fold("файл", 2),
            vec!["фа", "йл"],
            "знаки, а не байты: кириллица режется по буквам"
        );
        assert_eq!(fold("abc", 0), vec!["a", "b", "c"], "нулевая ширина — единица");
    }

    /// Сдвиг срезает начало и не выдумывает текст за краем.
    #[test]
    fn a_shift_cuts_the_start_and_nothing_more() {
        assert_eq!(shift("abcdef", 2), "cdef");
        assert_eq!(shift("abcdef", 0), "abcdef");
        assert_eq!(shift("ab", 5), "", "за краем — пусто");
        assert_eq!(shift("файл", 2), "йл");
    }
}
