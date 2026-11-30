//! Автопроверка структурированных файлов: JSON и TOML.
//!
//! Перенос из первой версии (`fm-ui/src/views/editor/validation.rs`): модель
//! решает, что проверять и как это назвать, а окно только показывает. Ошибка
//! одна на оба формата — иначе каждому месту пришлось бы знать про два типа.

use std::ops::Range;
use std::path::Path;

/// Формат, который проверяется.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    Json,
    Toml,
}

impl CheckKind {
    /// Короткая подпись для шапки и статуса.
    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Toml => "TOML",
        }
    }

    /// Идентификатор для протокола и палитры.
    pub fn id(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Toml => "toml",
        }
    }

    /// Что проверять по имени файла: только `.json` и `.toml`.
    pub fn for_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        if extension.eq_ignore_ascii_case("json") {
            Some(Self::Json)
        } else if extension.eq_ignore_ascii_case("toml") {
            Some(Self::Toml)
        } else {
            None
        }
    }
}

/// Ошибка проверки с координатами для шапки и gutter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckError {
    pub message: String,
    /// Номер строки, с 1.
    pub line: usize,
    /// Номер столбца, с 1.
    pub column: usize,
    /// Байтовый диапазон строки с ошибкой.
    pub range: Range<usize>,
}

impl From<crate::json::JsonError> for CheckError {
    fn from(error: crate::json::JsonError) -> Self {
        Self {
            message: error.message,
            line: error.line,
            column: error.column,
            range: error.range,
        }
    }
}

impl From<crate::toml_check::TomlError> for CheckError {
    fn from(error: crate::toml_check::TomlError) -> Self {
        Self {
            message: error.message,
            line: error.line,
            column: error.column,
            range: error.range,
        }
    }
}

/// Состояние автопроверки файла.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    /// Формат не проверяется — расширение не наше.
    Unsupported,
    /// Текст проверен, ошибок нет.
    Valid(CheckKind),
    Invalid { kind: CheckKind, error: CheckError },
}

impl CheckStatus {
    /// Строка для шапки редактора и нижней полосы.
    pub fn label(&self) -> String {
        match self {
            Self::Unsupported => String::new(),
            Self::Valid(kind) => format!("{}: ошибок нет", kind.label()),
            Self::Invalid { kind, error } => format!(
                "{}: строка {}, столбец {} — {}",
                kind.label(),
                error.line,
                error.column,
                error.message
            ),
        }
    }

    /// Строка, на которой стоит маркер в gutter.
    pub fn error_line(&self) -> Option<usize> {
        match self {
            Self::Invalid { error, .. } => Some(error.line),
            _ => None,
        }
    }
}

/// Проверить текст как документ указанного формата.
pub fn validate(kind: CheckKind, text: &str) -> Result<(), CheckError> {
    match kind {
        CheckKind::Json => crate::json::validate(text).map_err(CheckError::from),
        CheckKind::Toml => crate::toml_check::validate(text).map_err(CheckError::from),
    }
}

/// Проверить текст по имени файла: `None` — формат не наш, проверять нечего.
pub fn validate_for_path(path: &Path, text: &str) -> Option<CheckStatus> {
    let kind = CheckKind::for_path(path)?;
    Some(match validate(kind, text) {
        Ok(()) => CheckStatus::Valid(kind),
        Err(error) => CheckStatus::Invalid { kind, error },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_format_comes_from_the_extension_and_ignores_case() {
        assert_eq!(
            CheckKind::for_path(Path::new("/tmp/a.JSON")),
            Some(CheckKind::Json)
        );
        assert_eq!(
            CheckKind::for_path(Path::new("/tmp/a.toml")),
            Some(CheckKind::Toml)
        );
        assert_eq!(CheckKind::for_path(Path::new("/tmp/a.txt")), None);
        assert_eq!(CheckKind::for_path(Path::new("/tmp/json")), None);
    }

    #[test]
    fn a_broken_document_names_the_line_and_column() {
        let status = validate_for_path(&PathBuf::from("/tmp/a.json"), "{\n  \"a\": ,\n}")
            .expect("формат наш");
        match status {
            CheckStatus::Invalid { kind, error } => {
                assert_eq!(kind, CheckKind::Json);
                assert_eq!(error.line, 2);
                assert!(error.column > 0);
            }
            other => panic!("ожидалась ошибка, а пришло {other:?}"),
        }
    }

    #[test]
    fn a_valid_document_and_a_foreign_extension_are_both_quiet() {
        assert_eq!(
            validate_for_path(&PathBuf::from("Cargo.toml"), "[a]\nb = 1\n"),
            Some(CheckStatus::Valid(CheckKind::Toml))
        );
        assert_eq!(validate_for_path(Path::new("/tmp/notes.md"), "---"), None);
    }

    #[test]
    fn the_label_says_what_is_wrong_and_where() {
        let status = validate_for_path(Path::new("a.toml"), "a = \n").expect("формат наш");
        let label = status.label();
        assert!(label.starts_with("TOML: строка 1, столбец"), "{label}");
        assert_eq!(status.error_line(), Some(1));
        assert_eq!(CheckStatus::Valid(CheckKind::Json).error_line(), None);
        assert_eq!(CheckStatus::Unsupported.label(), "");
    }
}
