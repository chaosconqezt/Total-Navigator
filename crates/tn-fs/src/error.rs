//! Ошибки файловых операций: вариантами, не строками (инвариант I4).

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsError {
    NotFound {
        path: PathBuf,
    },
    PermissionDenied {
        path: PathBuf,
    },
    AlreadyExists {
        path: PathBuf,
    },
    NotADirectory {
        path: PathBuf,
    },
    /// Просмотр и правка работают с файлом; каталог открывается панелью.
    IsADirectory {
        path: PathBuf,
    },
    /// В файле NUL в первых килобайтах: текстом он не открывается, только hex.
    NotText {
        path: PathBuf,
    },
    /// Ряд частей порван: часть с номером выше есть, а `index` нет. Сборка отказывает **до**
    /// записи — половина файла с дыркой посередине хуже, чем отказ, а «файл собран» человек
    /// прочитал бы как «можно удалять части».
    MissingPart {
        path: PathBuf,
        index: usize,
    },
    /// Не обычный файл: FIFO, сокет или устройство. `File::open` на таком блокировал бы поток
    /// без отмены (а очередь однозадачная), поэтому отказ — до открытия, по `metadata`.
    SpecialFile {
        path: PathBuf,
    },
    /// Имя не прошло проверку по правилам места назначения (`FS-SAFETY.md` §5).
    BadName {
        name: String,
        problem: crate::names::NameProblem,
    },
    /// Возможность есть в Total Commander, но не на этой платформе (атрибуты Windows).
    Unsupported {
        what: &'static str,
    },
    /// Строка диалога не разобралась: лучше отказ, чем «применил как понял».
    BadAttributes {
        text: String,
    },
    Canceled,
    /// Файл изменился снаружи между чтением и записью: молча перезаписывать
    /// чужую правку нельзя, человек должен решить сам (`F5`/«Перезаписать»).
    ChangedOnDisk {
        path: PathBuf,
    },
    /// По пути, выбранному человеком, теперь другой элемент: подменили, пока задача ждала
    /// очереди или шёл диалог. Удалять «то, что сейчас по пути» нельзя (`FS-SAFETY.md` §3,
    /// `FM-80`) — для окончательного удаления это потеря чужих данных.
    ElementChanged {
        path: PathBuf,
    },
    /// У ссылки нет своих прав: права принадлежат записи, а `chmod` идёт **по ссылке** и меняет
    /// чужой файл — тот, который человек не выбирал. Отказ, а не догадка (`FM-54`, №3).
    SymlinkAttributes {
        path: PathBuf,
    },
    /// Копия записалась не так, как прочиталась: проверка после записи (`FM-60`) нашла расхождение.
    /// Публикации **не было** — часть остаётся под `.tn-part-*` и названа в `parts_left`; «скопировано»
    /// без сверки не говорится. Это не ошибка диска в смысле «диск сказал нет»: диск сказал «да», а
    /// байты не те.
    VerifyFailed {
        source: PathBuf,
        target: PathBuf,
        what: crate::ops::VerifyWhat,
    },
    /// Корзина недоступна (нет каталога, нет прав, система не дала платформенную часть).
    /// Отдельный отказ, а не пустой список: «вернуть нельзя» и «там ничего нет» — разные факты,
    /// и человеку нужно знать, какой именно (`FM-77`, `FS-SAFETY.md` §7).
    TrashUnavailable {
        message: String,
    },
    /// Запись не закончилась, и временное имя оставлено для проверки: оно могло быть подменено.
    /// Код и исходный путь ошибки остаются прежними; тип несёт также имя кандидата на остаток.
    WithTemporary {
        cause: Box<FsError>,
        temporary: PathBuf,
    },
    Io {
        path: Option<PathBuf>,
        message: String,
    },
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

    /// Строка для протокола: `error: <wire>`. Одно место вместо двух десятков копий
    /// `format!("{}: {error}", …)` в `tn-shell`. У `changed-on-disk` подробности нет: протокол обещает ровно
    /// `changed-on-disk`, а «файл изменён снаружи» — фраза заголовка окна.
    pub fn wire(&self) -> String {
        match self {
            FsError::ChangedOnDisk { .. } => self.code().to_string(),
            _ => format!("{}: {self}", self.code()),
        }
    }

    /// Временное имя, которое после ошибки нужно проверить вручную. Принадлежность не доказана.
    pub fn temporary_path(&self) -> Option<&Path> {
        match self {
            FsError::WithTemporary { temporary, .. } => Some(temporary),
            _ => None,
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
            FsError::MissingPart { .. } => "missing-part",
            FsError::SpecialFile { .. } => "special-file",
            FsError::BadName { .. } => "bad-name",
            FsError::Unsupported { .. } => "unsupported",
            FsError::BadAttributes { .. } => "bad-attributes",
            FsError::Canceled => "canceled",
            FsError::ChangedOnDisk { .. } => "changed-on-disk",
            FsError::ElementChanged { .. } => "element-changed",
            FsError::SymlinkAttributes { .. } => "symlink-attributes",
            FsError::VerifyFailed { .. } => "verify-failed",
            FsError::TrashUnavailable { .. } => "trash-unavailable",
            FsError::WithTemporary { cause, .. } => cause.code(),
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
            | FsError::NotText { path }
            | FsError::SpecialFile { path }
            | FsError::MissingPart { path, .. }
            | FsError::ChangedOnDisk { path }
            | FsError::ElementChanged { path }
            | FsError::SymlinkAttributes { path } => Some(path),
            // Отказ проверки относится к тому, что не опубликовано: назначение и есть его путь.
            FsError::VerifyFailed { target, .. } => Some(target),
            FsError::WithTemporary { cause, .. } => cause.path(),
            FsError::Io { path, .. } => path.as_deref(),
            FsError::BadName { .. }
            | FsError::Unsupported { .. }
            | FsError::BadAttributes { .. }
            | FsError::TrashUnavailable { .. }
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
            FsError::IsADirectory { path } => {
                write!(f, "это каталог, а не файл: {}", path.display())
            }
            FsError::NotText { path } => write!(f, "двоичный файл: {}", path.display()),
            FsError::MissingPart { path, index } => write!(
                f,
                "ряд частей порван: нет части №{index} ({})",
                path.display()
            ),
            FsError::SpecialFile { path } => write!(
                f,
                "не обычный файл (FIFO, сокет или устройство): {}",
                path.display()
            ),
            FsError::BadName { name, problem } => {
                write!(f, "имя «{name}» неприемлемо: {problem:?}")
            }
            FsError::Unsupported { what } => {
                write!(f, "на этой платформе нет: {what}")
            }
            FsError::BadAttributes { text } => {
                write!(f, "атрибуты «{text}» не разобрались")
            }
            FsError::TrashUnavailable { message } => {
                write!(f, "корзина недоступна: {message}")
            }
            FsError::Canceled => write!(f, "отменено"),
            FsError::ChangedOnDisk { .. } => write!(f, "файл изменён снаружи"),
            FsError::ElementChanged { path } => write!(
                f,
                "элемент изменился, операция остановлена: {}",
                path.display()
            ),
            FsError::SymlinkAttributes { path } => write!(
                f,
                "у ссылки нет своих прав: менять права её цели — не то, что выбрано ({})",
                path.display()
            ),
            FsError::VerifyFailed {
                source: _,
                target,
                what,
            } => write!(
                f,
                "копия не совпала с прочитанным ({}) — не опубликована: {}",
                what.text(),
                target.display()
            ),
            FsError::WithTemporary { cause, temporary } => write!(
                f,
                "{cause}; проверьте временное имя: {} (оно могло быть подменено)",
                temporary.display()
            ),
            FsError::Io { path, message } => match path {
                Some(path) => write!(f, "{}: {message}", path.display()),
                None => write!(f, "{message}"),
            },
        }
    }
}
