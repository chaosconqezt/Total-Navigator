//! Автопроверка TOML по образцу `json`: строгий разбор, без правки текста.
//!
//! Перенос из первой версии (`fm-core/src/toml_check.rs`): ошибка `toml` несёт
//! диапазон в исходном документе; здесь он переводится в номер строки, столбца и
//! диапазон строки — для шапки, статуса и маркера в gutter.

use std::ops::Range;

/// Ошибка разбора TOML с координатами для UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TomlError {
    /// Краткое сообщение без служебного префикса с координатами.
    pub message: String,
    /// Номер строки, с 1.
    pub line: usize,
    /// Номер столбца, с 1.
    pub column: usize,
    /// Диапазон строки с ошибкой для маркера в gutter.
    pub range: Range<usize>,
}

/// Проверяет текст как TOML-документ. Успех — `Ok(())`.
pub fn validate(text: &str) -> Result<(), TomlError> {
    toml::from_str::<toml::Value>(text)
        .map(|_| ())
        .map_err(|error| {
            let start = error
                .span()
                .map(|span| clamp_boundary(text, span.start))
                .unwrap_or(0);
            let (line, column) = line_column(text, start);
            TomlError {
                // Сообщение `toml` кончается диапазоном (`... at line 3 column 5`):
                // координаты уже есть отдельными полями, в тексте они лишние.
                message: first_line(error.message()),
                line,
                column,
                range: crate::json::line_range(text, line).unwrap_or_default(),
            }
        })
}

/// Первая строка сообщения без хвоста с координатами.
fn first_line(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default().trim();
    match line.find(" at line ") {
        Some(cut) => line[..cut].trim_end().to_string(),
        None => line.to_string(),
    }
}

/// Строка и столбец (с 1) для байтового смещения.
fn line_column(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}

/// Смещение внутрь символа сдвигаем назад: срез `&text[..offset]` должен быть валиден.
fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_line_of_the_first_error() {
        let text = "[server]\nport = 8080\nname = \n";
        let error = validate(text).expect_err("invalid TOML");
        assert_eq!(error.line, 3);
        assert!(error.column > 0);
        assert_eq!(&text[error.range], "name = ");
    }

    #[test]
    fn the_message_does_not_repeat_the_coordinates() {
        // Первая версия оставляла хвост ` at line 3 column 5`: в шапке он дублировал
        // отдельные поля и ломал строку.
        let error = validate("[a]\nb = \n").expect_err("invalid TOML");
        assert!(!error.message.contains("at line"), "{}", error.message);
        assert!(!error.message.is_empty());
    }

    #[test]
    fn accepts_a_valid_document() {
        assert!(validate("[server]\nport = 8080\n").is_ok());
    }
}
