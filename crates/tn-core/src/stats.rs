//! Статистика документа: сколько строк, слов и знаков.
//! Считается один раз при открытии окна (`Viewer::into_viewer`), а не на каждой отрисовке: файл в
//! 8 МиБ пересчитывался бы каждый кадр. Строки — как в заголовке окна; слова — `split_whitespace`,
//! как в выделении правки; знаки — `chars` без переводов строк (двухбайтная буква — один знак).
//! Подписи собираются здесь же: `label` — протокол, `short` — футер.

/// Сколько в документе строк, слов и знаков.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub lines: usize,
    pub words: usize,
    pub chars: usize,
}

impl TextStats {
    /// Посчитать по строкам файла — ровно тем, что показывает окно.
    pub fn of(lines: &[String]) -> Self {
        Self {
            lines: lines.len(),
            words: lines.iter().map(|line| line.split_whitespace().count()).sum(),
            chars: lines.iter().map(|line| line.chars().count()).sum(),
        }
    }

    /// Подпись для протокола и меню: `строк: 40 · слов: 312 · знаков: 1980`. Родительный падеж во
    /// множественном числе взят по умолчанию — так подпись не меняется от числа и не даёт «1 строк».
    pub fn label(&self) -> String {
        format!(
            "строк: {} · слов: {} · знаков: {}",
            self.lines, self.words, self.chars
        )
    }

    /// Короткая подпись для футера окна: `слов: 312`.
    pub fn short(&self) -> String {
        format!("слов: {}", self.words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    #[test]
    fn an_empty_document_counts_nothing() {
        let stats = TextStats::of(&[]);
        assert_eq!(stats, TextStats::default());
        assert_eq!(stats.label(), "строк: 0 · слов: 0 · знаков: 0");
    }

    #[test]
    fn words_are_split_by_whitespace_not_by_lines() {
        let stats = TextStats::of(&lines("раз два\nтри"));
        assert_eq!(stats.lines, 2);
        assert_eq!(stats.words, 3);
        assert_eq!(stats.chars, "раз два".chars().count() + "три".chars().count());
        assert_eq!(stats.short(), "слов: 3");
    }

    #[test]
    fn signs_are_characters_not_bytes() {
        // «Ёж» — два знака и четыре байта: в подписи должно быть два.
        let stats = TextStats::of(&lines("Ёж"));
        assert_eq!(stats.chars, 2);
        assert_eq!(stats.words, 1);
    }

    #[test]
    fn empty_lines_are_lines_without_words() {
        let stats = TextStats::of(&lines("a\n\n\nb"));
        assert_eq!(stats.lines, 4);
        assert_eq!(stats.words, 2);
        assert_eq!(stats.chars, 2);
    }
}
