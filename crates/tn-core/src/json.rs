//! Проверка валидности JSON для редактора.
//!
//! Перенос из первой версии (`fm-core/src/json.rs`): разбор без построения дерева
//! значений — редактору нужен только факт ошибки и её место. Строка и колонка в
//! `serde_json` считаются с единицы; диапазон строки нужен для маркера в gutter.

use std::ops::Range;

/// Ошибка разбора JSON с местом в документе.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonError {
    /// Текст ошибки от `serde_json` (уже содержит `line` и `column`).
    pub message: String,
    /// Номер строки, с единицы.
    pub line: usize,
    /// Номер колонки, с единицы.
    pub column: usize,
    /// Байтовый диапазон строки ошибки для подсветки.
    pub range: Range<usize>,
}

/// Проверяет текст как строгий JSON. Комментарии и висячие запятые — ошибка.
pub fn validate(text: &str) -> Result<(), JsonError> {
    // `Value` вместо `IgnoredAny`: лишней зависимости `serde` в крейте нет, а
    // файлы редактора и так ограничены восемью мебибайтами (`tn_fs::textfile`).
    serde_json::from_str::<serde_json::Value>(text)
        .map(|_| ())
        .map_err(|error| {
            let line = error.line();
            let column = error.column();
            JsonError {
                message: error.to_string(),
                line,
                column,
                range: line_range(text, line).unwrap_or_default(),
            }
        })
}

/// Байтовый диапазон строки `line` (с единицы) без завершающего перевода строки.
pub fn line_range(text: &str, line: usize) -> Option<Range<usize>> {
    if line == 0 {
        return None;
    }
    if text.is_empty() {
        return (line == 1).then_some(0..0);
    }

    let mut start = 0;
    for (index, segment) in text.split_inclusive('\n').enumerate() {
        if index + 1 == line {
            let content = segment.strip_suffix('\n').unwrap_or(segment);
            let content = content.strip_suffix('\r').unwrap_or(content);
            return Some(start..start + content.len());
        }
        start += segment.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_line_of_the_first_error() {
        let text = "{\n  \"ok\": 1,\n  \"bad\": ,\n}";
        let error = validate(text).expect_err("invalid JSON");
        assert_eq!(error.line, 3);
        assert!(error.column > 0);
        assert_eq!(&text[error.range], "  \"bad\": ,");
    }

    #[test]
    fn line_range_keeps_utf8_boundaries() {
        let text = "{\r\n  \"имя\": 1\r\n}";
        let range = line_range(text, 2).expect("second line");
        assert_eq!(&text[range], "  \"имя\": 1");
    }

    #[test]
    fn accepts_a_valid_document() {
        assert!(validate("{\"items\":[1,2,3]}").is_ok());
    }
}
