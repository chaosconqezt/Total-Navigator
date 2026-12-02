//! Общее у двух окон текста: поиск, шаг по совпадениям, прокрутка.
//! Просмотр (`F3`) и правка (`F4`) — разные окна, но поиск без учёта регистра, шаг по совпадениям
//! по кругу и прокрутка с ограничением у них дословно одни. Выбор следующего совпадения сюда не
//! вошёл: просмотр листает список, правка ищет ближайшее к каретке.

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

/// Номера строк **с единицы**, где встречается `query`: список совпадений просмотра. Одна строка —
/// одно совпадение: просмотр листает строки, а не вхождения, и «7 совпадений» значило бы 7 остановок.
pub fn matching_lines<S: AsRef<str>>(lines: &[S], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.as_ref().to_lowercase().contains(&needle))
        .map(|(index, _)| index + 1)
        .collect()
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
            matching_lines(&lines, "два"),
            vec![1, 2],
            "строка — одно совпадение"
        );
    }

    #[test]
    fn an_empty_query_finds_nothing_in_the_editor_and_everything_in_the_viewer() {
        // Так было до выноса: правка ищет вхождения, и «пустое» для неё — не поиск;
        // просмотр листает строки, и пустая строка в списке остаётся.
        let lines = vec!["a".to_string(), "b".to_string()];
        assert!(match_positions(&lines, "").is_empty());
        assert_eq!(matching_lines(&lines, ""), vec![1, 2]);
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
