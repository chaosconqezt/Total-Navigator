//! Ошибки файловых операций: вариантами, не строками (инвариант I4).

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsError {
    NotFound { path: PathBuf },
    PermissionDenied { path: PathBuf },
    AlreadyExists { path: PathBuf },
    NotADirectory { path: PathBuf },
    /// Просмотр и правка работают с файлом; каталог открывается панелью.
    IsADirectory { path: PathBuf },
    /// В файле NUL в первых килобайтах: текстом он не открывается, только hex.
    NotText { path: PathBuf },
    /// Имя не прошло проверку по правилам места назначения (`FS-SAFETY.md` §5).
    BadName {
        name: String,
        problem: crate::names::NameProblem,
    },
    /// Возможность есть в Total Commander, но не на этой платформе (атрибуты Windows).
    Unsupported { what: &'static str },
    /// Строка диалога не разобралась: лучше отказ, чем «применил как понял».
    BadAttributes { text: String },
    Canceled,
    Io { path: Option<PathBuf>, message: String },
}

impl FsError {
    pub fn from_io(error: &std::io::Error, path: &Path) -> Self {
        let path = path.to_path_buf();
        match error.kind() {
            std::io::ErrorKind::NotFound => FsError::NotFound { path },
            std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied { path },
            std::io::ErrorKind::AlreadyExists => FsError::AlreadyExists { path },
            std::io::ErrorKind::NotADirectory => FsError::NotADirectory { path },
            _ => FsError::Io {
                path: Some(path),
                message: error.to_string(),
            },
        }
    }

    /// Код для протокола и логов; текст для человека живёт во вьюхе.
    pub fn code(&self) -> &'static str {
        match self {
            FsError::NotFound { .. } => "not-found",
            FsError::PermissionDenied { .. } => "permission-denied",
            FsError::AlreadyExists { .. } => "already-exists",
            FsError::NotADirectory { .. } => "not-a-directory",
            FsError::IsADirectory { .. } => "is-a-directory",
            FsError::NotText { .. } => "not-text",
            FsError::BadName { .. } => "bad-name",
            FsError::Unsupported { .. } => "unsupported",
            FsError::BadAttributes { .. } => "bad-attributes",
            FsError::Canceled => "canceled",
            FsError::Io { .. } => "io",
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            FsError::NotFound { path }
            | FsError::PermissionDenied { path }
            | FsError::AlreadyExists { path }
            | FsError::NotADirectory { path }
            | FsError::IsADirectory { path }
            | FsError::NotText { path } => Some(path),
            FsError::Io { path, .. } => path.as_deref(),
            FsError::BadName { .. }
            | FsError::Unsupported { .. }
            | FsError::BadAttributes { .. }
            | FsError::Canceled => None,
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FsError::NotFound { path } => write!(f, "не найдено: {}", path.display()),
            FsError::PermissionDenied { path } => write!(f, "нет доступа: {}", path.display()),
            FsError::AlreadyExists { path } => write!(f, "уже существует: {}", path.display()),
            FsError::NotADirectory { path } => write!(f, "не каталог: {}", path.display()),
            FsError::IsADirectory { path } => write!(f, "это каталог, а не файл: {}", path.display()),
            FsError::NotText { path } => write!(f, "двоичный файл: {}", path.display()),
            FsError::BadName { name, problem } => {
                write!(f, "имя «{name}» неприемлемо: {problem:?}")
            }
            FsError::Unsupported { what } => {
                write!(f, "на этой платформе нет: {what}")
            }
            FsError::BadAttributes { text } => {
                write!(f, "атрибуты «{text}» не разобрались")
            }
            FsError::Canceled => write!(f, "отменено"),
            FsError::Io { path, message } => match path {
                Some(path) => write!(f, "{}: {message}", path.display()),
                None => write!(f, "{message}"),
            },
        }
    }
}
