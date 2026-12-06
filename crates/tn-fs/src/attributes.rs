//! Атрибуты файла: на Windows — четыре бита Total Commander, на Unix — права.
//! Маски совпадают с `FILE_ATTRIBUTE_*`, порядок строк в диалоге — «только чтение, скрытый, системный,
//! архивный». Запись под наши `FsError`: на Unix атрибутов, кроме «только чтение», нет, и это
//! **сказано ошибкой**, а не молчанием.

use std::path::Path;

use crate::error::FsError;

/// Только чтение (Windows `FILE_ATTRIBUTE_READONLY`).
pub const READONLY: u32 = 0x1;
/// Скрытый (Windows `FILE_ATTRIBUTE_HIDDEN`).
pub const HIDDEN: u32 = 0x2;
/// Системный (Windows `FILE_ATTRIBUTE_SYSTEM`).
pub const SYSTEM: u32 = 0x4;
/// Архивный (Windows `FILE_ATTRIBUTE_ARCHIVE`).
pub const ARCHIVE: u32 = 0x20;

/// Четыре атрибута, которые показывает и меняет диалог, в порядке строк TC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
    pub archive: bool,
}

impl Attributes {
    /// Буквы диалога: `r` — только чтение, `h` — скрытый, `s` — системный, `a` — архивный.
    pub const LETTERS: [char; 4] = ['r', 'h', 's', 'a'];

    /// Из маски Windows (лишние биты отбрасываются).
    pub fn from_mask(mask: u32) -> Self {
        Self {
            readonly: mask & READONLY != 0,
            hidden: mask & HIDDEN != 0,
            system: mask & SYSTEM != 0,
            archive: mask & ARCHIVE != 0,
        }
    }

    /// В маску Windows (только наши четыре бита).
    pub fn mask(&self) -> u32 {
        let mut mask = 0;
        if self.readonly {
            mask |= READONLY;
        }
        if self.hidden {
            mask |= HIDDEN;
        }
        if self.system {
            mask |= SYSTEM;
        }
        if self.archive {
            mask |= ARCHIVE;
        }
        mask
    }

    /// Строка диалога: четыре позиции, выключенный атрибут — `-` (`r--a`). Позиции фиксированы:
    /// человек правит строку как таблицу, поэтому `rhsa` и `-h--` читаются с одного места.
    pub fn label(&self) -> String {
        let flags = [self.readonly, self.hidden, self.system, self.archive];
        Self::LETTERS
            .iter()
            .zip(flags)
            .map(|(letter, on)| if on { *letter } else { '-' })
            .collect()
    }

    /// Разбор строки диалога: буквы `r/h/s/a` в любом порядке, `-` и пробелы — «выключено».
    /// Неизвестная буква — `None`: молча проигнорированная опечатка значила бы «нажал ОК и получил не то».
    pub fn parse(text: &str) -> Option<Self> {
        let mut attributes = Self::default();
        for ch in text.chars() {
            match ch {
                'r' | 'R' => attributes.readonly = true,
                'h' | 'H' => attributes.hidden = true,
                's' | 'S' => attributes.system = true,
                'a' | 'A' => attributes.archive = true,
                '-' | '+' | ' ' | '\t' | ',' | ';' => {}
                _ => return None,
            }
        }
        Some(attributes)
    }
}

/// Что человек изменил в карточке свойств: биты атрибутов и/или права. Патч, а не готовое
/// состояние: `None` — «эту часть не трогали»; пустой патч — «Применить» недоступна, записи нет.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttributePatch {
    /// Четыре бита Windows. На Unix несёт только «только чтение».
    pub attributes: Option<Attributes>,
    /// Права `*nix`: девять бит `rwx`. На Windows всегда `None`.
    pub permissions: Option<u32>,
    /// Даты: то, что человек вписал в строку окна свойств.
    pub times: Option<TimePatch>,
}

/// Правка даты: тронутая строка и её новое значение.
/// Здесь только «изменён»: на Linux через проверенный дескриптор, на остальных ОС через `set_times`.
/// Дату создания `std` не меняет вовсе (на Windows это ручка файла и `SetFileTime`), а на *nix её не
/// правит и система, поэтому «создан» в окне остаётся показом.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimePatch {
    pub modified: Option<std::time::SystemTime>,
}

impl AttributePatch {
    /// Пустой патч: ни одного изменения.
    pub fn is_empty(&self) -> bool {
        self.attributes.is_none()
            && self.permissions.is_none()
            && self
                .times
                .map(|times| times.modified.is_none())
                .unwrap_or(true)
    }
}

/// Текущие атрибуты элемента: на Windows четыре бита, на Unix «только чтение». Отдельная дверь
/// от `current_text`: окну нужны биты (по ним строятся галочки), текстовому диалогу — строка.
pub fn read(path: &Path) -> Result<Attributes, FsError> {
    platform_read(path)
}

/// Платформенная часть `read`: у каждой ОС своя, без `allow(unreachable_code)` в теле.
#[cfg(windows)]
fn platform_read(path: &Path) -> Result<Attributes, FsError> {
    read_windows(path)
}

/// На Unix из четырёх битов Windows есть только «только чтение»: его и показываем,
/// остальные — выключены и не притворяются доступными.
#[cfg(unix)]
fn platform_read(path: &Path) -> Result<Attributes, FsError> {
    let perms = crate::link::permissions(path).ok_or_else(|| FsError::NotFound {
        path: path.to_path_buf(),
    })?;
    Ok(Attributes {
        readonly: perms.mode & 0o222 == 0,
        ..Attributes::default()
    })
}

/// Ни Windows, ни Unix: атрибутов нет — честный отказ.
#[cfg(not(any(windows, unix)))]
fn platform_read(path: &Path) -> Result<Attributes, FsError> {
    let _ = path;
    Err(FsError::Unsupported {
        what: "атрибуты"
    })
}

/// Записать патч карточки свойств: то, что тронули, и только его.
///
/// Сперва проверка, потом запись: патч пустой — не ошибка, а «нечего делать».
pub fn apply_patch(path: &Path, patch: &AttributePatch) -> Result<(), FsError> {
    if patch.is_empty() {
        return Ok(());
    }
    // Даты — до битов: «только чтение», поставленное первым, закрыло бы запись
    // времени на том же файле, и окно соврало бы про порядок.
    let mut changed_time = false;
    if let Some(times) = &patch.times
        && let Some(modified) = times.modified
    {
        set_modified(path, modified)?;
        changed_time = true;
    }
    match platform_apply(path, patch) {
        Err(error) if changed_time => Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: format!(
                "дата уже изменена, следующий шаг завершился ошибкой и тоже мог частично измениться: {}",
                error.wire()
            ),
        }),
        result => result,
    }
}

/// Патч окна свойств применяет шаги только к показанному снимку. Между шагами
/// имя может измениться: тогда следующий шаг отказывает и называет частичный эффект.
#[cfg(target_os = "linux")]
pub fn apply_patch_confirmed(
    shot: &crate::ops::Snapshot,
    patch: &AttributePatch,
) -> Result<(), FsError> {
    if patch.is_empty() {
        return Ok(());
    }
    if patch.permissions.is_none()
        && patch
            .attributes
            .is_some_and(|attributes| attributes.hidden || attributes.system || attributes.archive)
    {
        return Err(FsError::Unsupported {
            what: "скрытый/системный/архивный атрибут",
        });
    }
    let mut current = shot.clone();
    let mut changed_time = false;
    if let Some(when) = patch.times.and_then(|times| times.modified) {
        current = set_modified_checked(&current, when, || {})?;
        changed_time = true;
    }
    let apply_bits = || -> Result<(), FsError> {
        if let Some(mode) = patch.permissions {
            crate::link::set_permissions_confirmed(&current, crate::Perms { mode: mode & 0o777 })
        } else if let Some(attributes) = patch.attributes {
            if attributes.hidden || attributes.system || attributes.archive {
                return Err(FsError::Unsupported {
                    what: "скрытый/системный/архивный атрибут",
                });
            }
            crate::link::set_readonly_confirmed(&current, attributes.readonly)
        } else {
            Ok(())
        }
    };
    match apply_bits() {
        Err(error) if changed_time => Err(FsError::Io {
            path: Some(shot.path.clone()),
            message: format!(
                "дата уже изменена, следующий шаг мог частично измениться: {}",
                error.wire()
            ),
        }),
        result => result,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn apply_patch_confirmed(
    _shot: &crate::ops::Snapshot,
    patch: &AttributePatch,
) -> Result<(), FsError> {
    if patch.is_empty() {
        return Ok(());
    }
    Err(FsError::Unsupported {
        what: "изменение свойств выбранного объекта без гонки на этой платформе",
    })
}

/// Биты патча — платформенно: Windows пишет четыре бита, Unix — права.
#[cfg(windows)]
fn platform_apply(path: &Path, patch: &AttributePatch) -> Result<(), FsError> {
    match patch.attributes {
        Some(attributes) => write_windows(path, attributes),
        None => Ok(()),
    }
}

/// Права на Unix — это и есть галочки (три тройки `rwx`): пишем их одним `set_permissions`,
/// а бит «только чтение» отдельно не трогаем — он уже входит в `u-w`.
#[cfg(unix)]
fn platform_apply(path: &Path, patch: &AttributePatch) -> Result<(), FsError> {
    if let Some(mode) = patch.permissions {
        return crate::link::set_permissions(path, crate::Perms { mode: mode & 0o777 });
    }
    if let Some(attributes) = patch.attributes {
        let perms = crate::link::permissions(path).ok_or_else(|| FsError::NotFound {
            path: path.to_path_buf(),
        })?;
        let mut mode = perms.mode & 0o777;
        if attributes.readonly {
            mode &= !0o222;
        } else {
            mode |= 0o200;
        }
        return crate::link::set_permissions(path, crate::Perms { mode });
    }
    Ok(())
}

/// Ни Windows, ни Unix: битов нет — честный отказ (даты выше уже записаны).
#[cfg(not(any(windows, unix)))]
fn platform_apply(path: &Path, patch: &AttributePatch) -> Result<(), FsError> {
    let _ = (path, patch);
    Err(FsError::Unsupported {
        what: "атрибуты"
    })
}

/// Поставить «изменён»: одна дверь на обе платформы.
/// `set_times` есть с 1.75 и не требует ни крейта, ни `unsafe`. Ручка нужна с правом записи (Windows
/// иначе отказывает по правам), а каталог на Unix открывается только на чтение — поэтому пробуем оба
/// вида и говорим ошибкой, лишь когда не вышло ни одного.
#[cfg(not(target_os = "linux"))]
fn set_modified(path: &Path, when: std::time::SystemTime) -> Result<(), FsError> {
    // Файл или каталог: `open` на запись FIFO блокируется до появления читателя — навсегда.
    let kind = std::fs::metadata(path)
        .map_err(|error| FsError::from_io(&error, path))?
        .file_type();
    if !(kind.is_file() || kind.is_dir()) {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    let times = std::fs::FileTimes::new().set_modified(when);
    let writable = std::fs::OpenOptions::new().write(true).open(path);
    let file = match writable {
        Ok(file) => file,
        Err(_) => std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?,
    };
    file.set_times(times)
        .map_err(|error| FsError::from_io(&error, path))
}

/// Linux: дата меняется через удерживаемый O_PATH и проверенный procfs, без открытия FIFO
/// и без перехода по подменённой заключительной ссылке.
#[cfg(target_os = "linux")]
fn set_modified(path: &Path, when: std::time::SystemTime) -> Result<(), FsError> {
    set_modified_with(path, when, || {})
}

#[cfg(target_os = "linux")]
fn set_modified_with(
    path: &Path,
    when: std::time::SystemTime,
    before_open: impl FnOnce(),
) -> Result<(), FsError> {
    let meta = std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if meta.file_type().is_symlink() {
        return Err(FsError::SymlinkAttributes {
            path: path.to_path_buf(),
        });
    }
    if !(meta.is_file() || meta.is_dir()) {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    let expected = crate::ops::snapshot_from_metadata(path, &meta);
    set_modified_checked(&expected, when, before_open).map(|_| ())
}

#[cfg(target_os = "linux")]
fn set_modified_checked(
    expected: &crate::ops::Snapshot,
    when: std::time::SystemTime,
    before_open: impl FnOnce(),
) -> Result<crate::ops::Snapshot, FsError> {
    use rustix::fs::{self, AtFlags, Mode, OFlags, Timespec, Timestamps, UTIME_OMIT};
    use std::os::fd::AsRawFd;
    let path = expected.path.as_path();
    if expected.is_symlink {
        return Err(FsError::SymlinkAttributes {
            path: path.to_path_buf(),
        });
    }
    let (seconds, nanos) = match when.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => (i128::from(duration.as_secs()), duration.subsec_nanos()),
        Err(error) => {
            let duration = error.duration();
            let nanos = duration.subsec_nanos();
            (
                -(i128::from(duration.as_secs())) - if nanos == 0 { 0 } else { 1 },
                if nanos == 0 { 0 } else { 1_000_000_000 - nanos },
            )
        }
    };
    let seconds = i64::try_from(seconds).map_err(|_| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "дата вне допустимого диапазона".to_string(),
    })?;
    let times = Timestamps {
        last_access: Timespec {
            tv_sec: 0,
            tv_nsec: UTIME_OMIT,
        },
        last_modification: Timespec {
            tv_sec: seconds,
            tv_nsec: nanos as _,
        },
    };
    before_open();
    let err = |error: rustix::io::Errno| {
        FsError::from_io(
            &std::io::Error::from_raw_os_error(error.raw_os_error()),
            path,
        )
    };
    let handle = std::fs::File::from(
        fs::open(
            path,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(err)?,
    );
    let opened = handle
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !expected.same_element(&crate::ops::snapshot_from_metadata(path, &opened))
        || !expected.still_same()
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    if !(opened.is_file() || opened.is_dir()) {
        return Err(FsError::SpecialFile {
            path: path.to_path_buf(),
        });
    }
    let proc = fs::open(
        "/proc/self/fd",
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    if fs::fstatfs(&proc).map_err(err)?.f_type as u64 != 0x9fa0 {
        return Err(FsError::Unsupported {
            what: "нет проверенного procfs для изменения даты",
        });
    }
    fs::utimensat(
        &proc,
        handle.as_raw_fd().to_string().as_str(),
        &times,
        AtFlags::empty(),
    )
    .map_err(err)?;
    let after = handle.metadata().map_err(|error| FsError::Io {
        path: Some(path.to_path_buf()),
        message: format!("дата изменена, но повторная проверка не удалась: {error}"),
    })?;
    let updated = crate::ops::snapshot_from_metadata(path, &after);
    if !updated.still_same() {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "дата изменена у открытого объекта, но имя изменилось; проверьте оба пути"
                .to_string(),
        });
    }
    Ok(updated)
}

/// Что диалог показывает сейчас: на Windows — буквы атрибутов, на Unix — права.
pub fn current_text(path: &Path) -> Result<String, FsError> {
    platform_text(path)
}

#[cfg(windows)]
fn platform_text(path: &Path) -> Result<String, FsError> {
    Ok(read_windows(path)?.label())
}

#[cfg(unix)]
fn platform_text(path: &Path) -> Result<String, FsError> {
    crate::link::permissions(path)
        .map(|perms| perms.label())
        .ok_or_else(|| FsError::NotFound {
            path: path.to_path_buf(),
        })
}

/// Ни Windows, ни Unix: атрибутов нет — честный отказ.
#[cfg(not(any(windows, unix)))]
fn platform_text(path: &Path) -> Result<String, FsError> {
    let _ = path;
    Err(FsError::Unsupported {
        what: "атрибуты"
    })
}

/// Применить строку из диалога: на Windows — буквы атрибутов, на Unix — права.
pub fn apply_text(path: &Path, text: &str) -> Result<(), FsError> {
    platform_apply_text(path, text)
}

/// Текстовая форма действует на объект из снимка, а не на нынешний курсор или подменённое имя.
#[cfg(target_os = "linux")]
pub fn apply_text_confirmed(shot: &crate::ops::Snapshot, text: &str) -> Result<(), FsError> {
    if shot.is_symlink {
        return Err(FsError::SymlinkAttributes {
            path: shot.path.clone(),
        });
    }
    if !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: shot.path.clone(),
        });
    }
    if let Some(attributes) = Attributes::parse(text) {
        if attributes.hidden || attributes.system || attributes.archive {
            return Err(FsError::Unsupported {
                what: "скрытый/системный/архивный атрибут",
            });
        }
        crate::link::set_readonly_confirmed(shot, attributes.readonly)
    } else {
        let perms = crate::Perms::parse(text).ok_or_else(|| FsError::BadAttributes {
            text: text.to_string(),
        })?;
        crate::link::set_permissions_confirmed(shot, perms)
    }
}

#[cfg(not(target_os = "linux"))]
pub fn apply_text_confirmed(_shot: &crate::ops::Snapshot, _text: &str) -> Result<(), FsError> {
    Err(FsError::Unsupported {
        what: "изменение атрибутов выбранного объекта без гонки на этой платформе",
    })
}

#[cfg(windows)]
fn platform_apply_text(path: &Path, text: &str) -> Result<(), FsError> {
    let attributes = Attributes::parse(text).ok_or(FsError::BadAttributes {
        text: text.to_string(),
    })?;
    write_windows(path, attributes)
}

#[cfg(unix)]
fn platform_apply_text(path: &Path, text: &str) -> Result<(), FsError> {
    if let Some(attributes) = Attributes::parse(text) {
        // На Unix есть только «только чтение»: остальные три атрибута — понятие
        // Windows, и обещать их здесь было бы враньём.
        if attributes.hidden || attributes.system || attributes.archive {
            return Err(FsError::Unsupported {
                what: "скрытый/системный/архивный атрибут",
            });
        }
        let mut perms = crate::link::permissions(path).ok_or_else(|| FsError::NotFound {
            path: path.to_path_buf(),
        })?;
        let mut mode = perms.mode & 0o777;
        // «Только чтение» на Unix — это снятые биты записи; остальные права
        // сохраняются как были (иначе `r---` на файле `640` давал бы `444`).
        if attributes.readonly {
            mode &= !0o222;
        } else {
            mode |= 0o200;
        }
        perms.mode = mode;
        return crate::link::set_permissions(path, perms);
    }
    match crate::Perms::parse(text) {
        Some(perms) => crate::link::set_permissions(path, perms),
        None => Err(FsError::BadAttributes {
            text: text.to_string(),
        }),
    }
}

/// Ни Windows, ни Unix: атрибутов нет — честный отказ.
#[cfg(not(any(windows, unix)))]
fn platform_apply_text(path: &Path, text: &str) -> Result<(), FsError> {
    let _ = (path, text);
    Err(FsError::Unsupported {
        what: "атрибуты"
    })
}

#[cfg(windows)]
fn read_windows(path: &Path) -> Result<Attributes, FsError> {
    use std::os::windows::fs::MetadataExt as _;
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    Ok(Attributes::from_mask(metadata.file_attributes()))
}

#[cfg(windows)]
fn write_windows(path: &Path, attributes: Attributes) -> Result<(), FsError> {
    write_windows_with(path, attributes, resolve_system_attrib, run_attrib_process)
}

/// Windows-вызов с внедрёнными resolver/runner: тесты могут проверить выбранный exe,
/// не запуская `attrib` и не трогая глобальный `PATH`.
#[cfg(windows)]
fn write_windows_with(
    path: &Path,
    attributes: Attributes,
    resolve: impl FnOnce() -> std::io::Result<std::path::PathBuf>,
    run: impl FnOnce(&Path, &[String], &Path) -> std::io::Result<std::process::Output>,
) -> Result<(), FsError> {
    // «Только чтение» ставит `std` (свой `unsafe` рабочее пространство запрещает линтом). Скрытый,
    // системный и архивный `std` ставить не умеет, а `SetFileAttributesW` требует `unsafe` — поэтому
    // три бита едут через штатный `attrib`. Вызов идёт по действию человека, а не в кадре.
    let current = read_windows(path)?;

    // Буквы те же, что в диалоге: `h`, `s`, `a`.
    let mut flags: Vec<String> = Vec::new();
    for (bit, letter) in [(HIDDEN, 'h'), (SYSTEM, 's'), (ARCHIVE, 'a')] {
        let was = current.mask() & bit != 0;
        let want = attributes.mask() & bit != 0;
        if was != want {
            flags.push(format!("{}{letter}", if want { '+' } else { '-' }));
        }
    }

    // Разрешить exe до первого изменения: если системный путь недоступен, не менять хотя бы
    // «только чтение» и затем сообщать о частичном применении. Resolver не ищет через PATH.
    let executable = if flags.is_empty() {
        None
    } else {
        Some(resolve_attrib_for_path(path, resolve)?)
    };

    if current.readonly != attributes.readonly {
        let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
        let mut permissions = metadata.permissions();
        permissions.set_readonly(attributes.readonly);
        std::fs::set_permissions(path, permissions)
            .map_err(|error| FsError::from_io(&error, path))?;
    }

    if let Some(executable) = executable {
        let output = run(&executable, &flags, path).map_err(|error| FsError::Io {
            path: Some(path.to_path_buf()),
            message: format!("не удалось запустить системный attrib.exe: {error}"),
        })?;
        if !output.status.success() {
            return Err(FsError::Io {
                path: Some(path.to_path_buf()),
                message: String::from_utf8_lossy(&output.stdout).trim().to_string(),
            });
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_local_drive_absolute(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    path.has_root()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
}

/// Разрешает только локальный, абсолютный `SystemRoot\System32\attrib.exe` из доверенного
/// источника; canonicalize исключает выход через промежуточную ссылку за пределы System32.
#[cfg(windows)]
fn resolve_attrib_from_system_root(system_root: &Path) -> std::io::Result<std::path::PathBuf> {
    let invalid_root = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "SystemRoot must be an absolute local drive path",
        )
    };
    if !is_local_drive_absolute(system_root) {
        return Err(invalid_root());
    }

    let root = std::fs::canonicalize(system_root)?;
    if !is_local_drive_absolute(&root) {
        return Err(invalid_root());
    }
    let system_dir = std::fs::canonicalize(root.join("System32"))?;
    if system_dir == root || !system_dir.starts_with(&root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "System32 resolved outside SystemRoot",
        ));
    }

    let executable = std::fs::canonicalize(system_dir.join("attrib.exe"))?;
    if executable == system_dir || !executable.starts_with(&system_dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "attrib.exe resolved outside System32",
        ));
    }
    if !std::fs::metadata(&executable)?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "System32\\attrib.exe is not a regular file",
        ));
    }
    Ok(executable)
}

/// HKLM задаёт корень установленной Windows; переменные окружения и `PATH` не участвуют.
#[cfg(windows)]
fn resolve_system_attrib() -> std::io::Result<std::path::PathBuf> {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let current_version = hklm.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")?;
    let system_root: String = current_version.get_value("SystemRoot")?;
    resolve_attrib_from_system_root(Path::new(&system_root))
}

/// `Command::new` получает проверенный абсолютный путь, а не короткое имя для поиска через PATH.
#[cfg(windows)]
fn run_attrib_process(
    executable: &Path,
    flags: &[String],
    path: &Path,
) -> std::io::Result<std::process::Output> {
    std::process::Command::new(executable)
        .args(flags)
        .arg(path)
        .output()
}

#[cfg(windows)]
fn resolve_attrib_for_path(
    path: &Path,
    resolve: impl FnOnce() -> std::io::Result<std::path::PathBuf>,
) -> Result<std::path::PathBuf, FsError> {
    let executable = resolve().map_err(|error| FsError::Io {
        path: Some(path.to_path_buf()),
        message: format!("не удалось безопасно разрешить системный attrib.exe: {error}"),
    })?;
    if !is_local_drive_absolute(&executable) {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message:
                "путь к системному attrib.exe не является локальным абсолютным; запуск отменён"
                    .to_string(),
        });
    }
    let is_attrib = executable
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("attrib.exe"));
    if !is_attrib {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "resolver вернул путь не к attrib.exe; запуск отменён".to_string(),
        });
    }
    Ok(executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_string_keeps_four_positions() {
        assert_eq!(Attributes::default().label(), "----");
        let attributes = Attributes {
            readonly: true,
            hidden: false,
            system: true,
            archive: true,
        };
        assert_eq!(attributes.label(), "r-sa");
        assert_eq!(Attributes::parse("r-sa"), Some(attributes));
    }

    #[test]
    fn parsing_refuses_unknown_letters_instead_of_ignoring_them() {
        assert_eq!(Attributes::parse("r-x"), None, "опечатка не проходит молча");
        assert_eq!(
            Attributes::parse("RHSA").map(|a| a.mask()),
            Some(READONLY | HIDDEN | SYSTEM | ARCHIVE)
        );
        assert_eq!(Attributes::parse(" - ").map(|a| a.mask()), Some(0));
    }

    #[test]
    fn the_mask_round_trips() {
        let attributes = Attributes::from_mask(READONLY | ARCHIVE);
        assert!(attributes.readonly && attributes.archive);
        assert!(!attributes.hidden && !attributes.system);
        assert_eq!(attributes.mask(), READONLY | ARCHIVE);
        // Чужие биты (0x400 — reparse point) в маску не попадают.
        assert_eq!(Attributes::from_mask(0x400).mask(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn windows_runner_uses_verified_system_path_not_path_spoof() {
        use std::os::windows::process::ExitStatusExt as _;

        let root =
            std::env::temp_dir().join(format!("tn-attrs-attrib-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let system_root = root.join("trusted-windows");
        let system32 = system_root.join("System32");
        let path_spoof = root.join("path-spoof");
        std::fs::create_dir_all(&system32).unwrap();
        std::fs::create_dir_all(&path_spoof).unwrap();

        let system_executable = system32.join("attrib.exe");
        let spoof_executable = path_spoof.join("attrib.exe");
        std::fs::write(&system_executable, b"test placeholder; never executed").unwrap();
        std::fs::write(&spoof_executable, b"PATH decoy; never executed").unwrap();
        let target = root.join("target.bin");
        std::fs::write(&target, b"target").unwrap();

        let expected_executable = resolve_attrib_from_system_root(&system_root).unwrap();
        assert_eq!(
            expected_executable,
            std::fs::canonicalize(&system_executable).unwrap()
        );
        assert_ne!(
            expected_executable,
            std::fs::canonicalize(&spoof_executable).unwrap(),
            "same-basename candidate in a PATH-like directory must not be selected"
        );

        let current = read_windows(&target).unwrap();
        let desired = Attributes {
            hidden: !current.hidden,
            ..current
        };
        let mut calls = Vec::new();
        // PATH не меняется глобально: поддельный кандидат существует на диске, а внедрённый
        // runner доказывает, какой абсолютный путь получил бы запуск. Ни один exe не выполняется.
        let result = write_windows_with(
            &target,
            desired,
            || resolve_attrib_from_system_root(&system_root),
            |executable, flags, target| {
                calls.push((
                    executable.to_path_buf(),
                    flags.to_vec(),
                    target.to_path_buf(),
                ));
                Ok(std::process::Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, expected_executable);
        assert_eq!(
            calls[0].0,
            std::fs::canonicalize(&system_executable).unwrap()
        );
        assert!(calls[0].0.is_absolute());
        assert_eq!(
            calls[0].1,
            vec![format!("{}h", if desired.hidden { '+' } else { '-' })]
        );
        assert_eq!(calls[0].2, target);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_runner_rejects_relative_resolver_path_without_fallback() {
        use std::os::windows::process::ExitStatusExt as _;

        let root =
            std::env::temp_dir().join(format!("tn-attrs-attrib-relative-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("target.bin");
        std::fs::write(&target, b"target").unwrap();

        let current = read_windows(&target).unwrap();
        let desired = Attributes {
            hidden: !current.hidden,
            ..current
        };
        let mut runner_called = false;
        let result = write_windows_with(
            &target,
            desired,
            || Ok(std::path::PathBuf::from("attrib.exe")),
            |_, _, _| {
                runner_called = true;
                Ok(std::process::Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            },
        );
        assert!(result.is_err(), "relative exe path must fail closed");
        assert!(!runner_called, "a relative path could be resolved via PATH");
        assert_eq!(read_windows(&target).unwrap(), current);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_resolver_checks_registry_path_without_executing_attrib() {
        let executable = resolve_system_attrib().unwrap();
        assert!(executable.is_absolute());
        assert!(std::fs::metadata(&executable).unwrap().is_file());
        assert!(
            executable
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| name.eq_ignore_ascii_case("attrib.exe"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_resolver_refuses_missing_attrib_in_root() {
        let root =
            std::env::temp_dir().join(format!("tn-attrs-attrib-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("System32")).unwrap();
        let result = resolve_attrib_from_system_root(&root);
        assert!(result.is_err(), "missing system binary must not use PATH");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn confirmed_readonly_uses_the_opened_objects_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "tn-attrs-confirmed-readonly-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, b"data").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o751)).unwrap();
        let shot = crate::ops::snapshot(&file).unwrap();
        apply_text_confirmed(&shot, "r").unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o551
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unsupported_confirmed_attributes_are_rejected_before_changing_time() {
        let dir =
            std::env::temp_dir().join(format!("tn-attrs-unsupported-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, b"data").unwrap();
        let shot = crate::ops::snapshot(&file).unwrap();
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        let patch = AttributePatch {
            attributes: Some(Attributes {
                hidden: true,
                ..Attributes::default()
            }),
            times: Some(TimePatch {
                modified: Some(std::time::UNIX_EPOCH),
            }),
            ..AttributePatch::default()
        };
        assert!(matches!(
            apply_patch_confirmed(&shot, &patch),
            Err(FsError::Unsupported { .. })
        ));
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn unix_keeps_read_only_and_refuses_the_windows_only_bits() {
        let dir = std::env::temp_dir().join(format!("tn-attrs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").expect("файл");

        // Права — как раньше: `640` из диалога.
        apply_text(&file, "640").expect("права ставятся");
        assert_eq!(
            crate::permissions(&file).expect("права").octal(),
            "640",
            "строка прав дошла до файла"
        );

        // Буква `r` здесь означает «только чтение» — это переводится в права.
        apply_text(&file, "r---").expect("только чтение");
        assert!(
            crate::permissions(&file)
                .expect("права")
                .label()
                .starts_with("r--"),
            "владелец больше не пишет"
        );

        // `h`, `s`, `a` — понятие Windows: честный отказ, а не тишина.
        let refused = apply_text(&file, "--s-").expect_err("системный атрибут только на Windows");
        assert_eq!(refused.code(), "unsupported");
        assert_eq!(
            current_text(&file).expect("текущие атрибуты").len(),
            9,
            "на Unix диалог показывает права, а не буквы"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod patch_tests {
    use super::*;

    /// Свой каталог на тест: `cargo test` идёт параллельно в одном процессе.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-patch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    #[test]
    fn an_empty_patch_writes_nothing() {
        // Пустой патч — это «применять нечего»: ни ошибки, ни записи.
        let patch = AttributePatch::default();
        assert!(patch.is_empty());
        let dir = scratch("empty");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").expect("файл");
        assert!(apply_patch(&file, &patch).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_patch_names_only_the_part_that_was_touched() {
        // Патч говорит только про тронутое: `permissions: None` — права не наши.
        let patch = AttributePatch {
            attributes: Some(Attributes {
                readonly: true,
                ..Attributes::default()
            }),
            permissions: None,
            times: None,
        };
        assert!(!patch.is_empty(), "тронутый бит делает патч непустым");
        assert!(
            patch.permissions.is_none(),
            "права не тронуты — и не пишутся"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_nine_bits_reach_the_file() {
        let dir = scratch("mode");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").expect("файл");
        // Три тройки из карточки: `rw-r-----`.
        let mode = 0o640;
        apply_patch(
            &file,
            &AttributePatch {
                attributes: None,
                permissions: Some(mode),
                times: None,
            },
        )
        .expect("права ставятся");
        assert_eq!(
            crate::permissions(&file).expect("права").octal(),
            "640",
            "маска дошла до файла целиком"
        );
        // `read` отдаёт «только чтение» тем же правилом, что и диалог: биты
        // записи у владельца нет — файл только для чтения.
        assert!(!read(&file).expect("атрибуты").readonly);
        apply_patch(
            &file,
            &AttributePatch {
                attributes: None,
                permissions: Some(0o440),
                times: None,
            },
        )
        .expect("права ставятся");
        assert!(read(&file).expect("атрибуты").readonly);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn changed_date_does_not_follow_a_substituted_symlink() {
        use std::os::unix::fs::symlink;
        let dir = scratch("time-swap");
        let selected = dir.join("selected");
        let saved = dir.join("saved");
        let foreign = dir.join("foreign");
        std::fs::write(&selected, b"selected").unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        let before = std::fs::metadata(&foreign).unwrap().modified().unwrap();
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let result = set_modified_with(&selected, when, || {
            std::fs::rename(&selected, &saved).unwrap();
            symlink(&foreign, &selected).unwrap();
        });
        assert!(matches!(result, Err(FsError::ElementChanged { .. })));
        assert_eq!(
            std::fs::metadata(&foreign).unwrap().modified().unwrap(),
            before
        );
        assert_eq!(std::fs::read(&saved).unwrap(), b"selected");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_touched_date_reaches_the_file_and_an_untouched_one_does_not() {
        // Даты — часть патча: тронутая уходит в файл, нетронутая не пишется.
        let dir = scratch("times");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").expect("файл");
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let patch = AttributePatch {
            attributes: None,
            permissions: None,
            times: Some(TimePatch {
                modified: Some(when),
            }),
        };
        assert!(!patch.is_empty(), "тронутая дата делает патч непустым");
        apply_patch(&file, &patch).expect("дата ставится");
        let after = std::fs::metadata(&file)
            .expect("метаданные")
            .modified()
            .expect("изменён");
        let seconds = after
            .duration_since(std::time::UNIX_EPOCH)
            .expect("после эпохи")
            .as_secs();
        assert_eq!(seconds, 1_000_000_000, "дата дошла до файла");
        // Патч с пустыми датами — «нечего делать»: `is_empty` не врёт.
        let empty = AttributePatch {
            attributes: None,
            permissions: None,
            times: Some(TimePatch::default()),
        };
        assert!(empty.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
