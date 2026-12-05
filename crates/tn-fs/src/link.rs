//! Ярлык и права доступа — то, что пункты TC «Создать ярлык…» и «Изменить атрибуты…» делают с файлом.
//! Ярлык — символическая ссылка рядом с целью. На Windows она требует прав администратора, поэтому
//! там честный отказ с объяснением, а не тихо созданный `.url`, который TC не считает ярлыком.

use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Имя ярлыка: `отчёт.txt` → `отчёт - ярлык.txt` (так подписывает ярлыки TC).
pub fn shortcut_name(target: &Path) -> String {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match target.extension().and_then(|extension| extension.to_str()) {
        Some(extension) => {
            let stem = name
                .strip_suffix(&format!(".{extension}"))
                .unwrap_or(name.as_str());
            format!("{stem} - ярлык.{extension}")
        }
        None => format!("{name} - ярлык"),
    }
}

/// Создать ярлык на `target` в каталоге `dir`; возвращает путь ярлыка. Существующий не
/// перезаписывается: `AlreadyExists` — это ответ, а не молчаливая замена чужого файла.
pub fn create_shortcut(target: &Path, dir: &Path) -> Result<PathBuf, FsError> {
    if !target.exists() {
        return Err(FsError::NotFound {
            path: target.to_path_buf(),
        });
    }
    let link = dir.join(shortcut_name(target));
    if link.exists() {
        return Err(FsError::AlreadyExists { path: link });
    }
    platform_link(target, &link)?;
    Ok(link)
}

#[cfg(unix)]
fn platform_link(target: &Path, link: &Path) -> Result<(), FsError> {
    std::os::unix::fs::symlink(target, link).map_err(|error| FsError::from_io(&error, link))
}

#[cfg(windows)]
fn platform_link(target: &Path, link: &Path) -> Result<(), FsError> {
    // На Windows ярлык — это `.lnk`, а не символическая ссылка. Делать `.lnk`
    // без COM означает `.url`, который TC ярлыком не считает; поэтому отказ.
    let _ = (target, link);
    Err(FsError::Io {
        path: Some(link.to_path_buf()),
        message: "ярлыки на Windows требуют .lnk: не поддерживается".to_string(),
    })
}

/// Права доступа: три группы по три бита, как их показывает `ls -l`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Perms {
    /// Права владельца, группы и остальных: три бита каждая.
    pub mode: u32,
}

impl Perms {
    /// Строка `rwxr-xr-x` для диалога и свойств.
    pub fn label(self) -> String {
        let mut out = String::with_capacity(9);
        for shift in [6, 3, 0] {
            let bits = (self.mode >> shift) & 0b111;
            out.push(if bits & 0b100 != 0 { 'r' } else { '-' });
            out.push(if bits & 0b010 != 0 { 'w' } else { '-' });
            out.push(if bits & 0b001 != 0 { 'x' } else { '-' });
        }
        out
    }

    /// Восьмеричная запись `644`, как в `chmod`.
    pub fn octal(self) -> String {
        format!("{:03o}", self.mode & 0o777)
    }

    /// Разобрать `rwxr-xr-x` или `755`. `None` — запись не наша.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if text.chars().all(|c| matches!(c, '0'..='7')) && text.len() <= 4 {
            let mode = u32::from_str_radix(text, 8).ok()? & 0o777;
            return Some(Self { mode });
        }
        let chars: Vec<char> = text.chars().collect();
        if chars.len() != 9 {
            return None;
        }
        let mut mode = 0u32;
        for (index, group) in chars.chunks(3).enumerate() {
            let mut bits = 0u32;
            if group[0] == 'r' {
                bits |= 0b100;
            } else if group[0] != '-' {
                return None;
            }
            if group[1] == 'w' {
                bits |= 0b010;
            } else if group[1] != '-' {
                return None;
            }
            if group[2] == 'x' {
                bits |= 0b001;
            } else if group[2] != '-' {
                return None;
            }
            mode |= bits << (6 - 3 * index as u32);
        }
        Some(Self { mode })
    }
}

/// Владелец файла: `uid` на *nix. На Windows владелец — из ACL (`GetSecurityInfo`), а это свой
/// `unsafe` в файловом слое; пока его не заводим, строка не показывается вовсе (`UI.md` §6: чего
/// слой не умеет, того в списке нет).
pub fn owner(path: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::symlink_metadata(path)
            .ok()
            .map(|metadata| metadata.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Ссылка ли это — по самой записи, не заглядывая в цель.
pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}

/// Права файла. На Windows понятия прав нет — `None`, и это честно.
///
/// У ссылки прав нет: `symlink_metadata` вернул бы `0777` — выдуманный режим, из которого «только
/// чтение» даёт `0555` для **цели** и добавляет ей право на исполнение. Поэтому у ссылки — `None`,
/// а менять её права отказывается `set_permissions` (`FM-54`, №3).
pub fn permissions(path: &Path) -> Option<Perms> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if metadata.file_type().is_symlink() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(Perms {
            mode: metadata.permissions().mode() & 0o777,
        })
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        None
    }
}

/// Сменить права. На Windows — только бит «только чтение».
///
/// Для ссылки — отказ `symlink-attributes`: `std::fs::set_permissions` идёт **по ссылке** и меняет
/// режим чужого файла. Правило §7 «ссылка это запись, её цель — чужая запись» действует и здесь:
/// без явного подтверждения цель не трогается (`FM-54`, №3).
pub fn set_permissions(path: &Path, perms: Perms) -> Result<(), FsError> {
    #[cfg(target_os = "linux")]
    {
        set_permissions_linux_with(path, perms, || {})
    }
    #[cfg(not(target_os = "linux"))]
    {
        set_permissions_by_path(path, perms)
    }
}

/// Закрепить запись через O_PATH, затем менять права через удерживаемый проверенный procfs.
/// Имя всё ещё может измениться после сверки: в этом случае права уже изменены у открытого
/// объекта, а не у подставленной ссылки, и ошибка сообщает о возможном эффекте.
#[cfg(target_os = "linux")]
fn set_permissions_linux_with(
    path: &Path,
    perms: Perms,
    before_open: impl FnOnce(),
) -> Result<(), FsError> {
    let initial =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if initial.file_type().is_symlink() {
        return Err(FsError::SymlinkAttributes {
            path: path.to_path_buf(),
        });
    }
    let expected = crate::ops::snapshot_from_metadata(path, &initial);
    set_permissions_linux_checked(&expected, perms, before_open)
}

/// Применить права к показанному ранее объекту, а не к его замене.
#[cfg(target_os = "linux")]
pub fn set_permissions_confirmed(
    expected: &crate::ops::Snapshot,
    perms: Perms,
) -> Result<(), FsError> {
    set_permissions_linux_checked(expected, perms, || {})
}

#[cfg(not(target_os = "linux"))]
pub fn set_permissions_confirmed(
    _expected: &crate::ops::Snapshot,
    _perms: Perms,
) -> Result<(), FsError> {
    Err(FsError::Unsupported {
        what: "изменение прав выбранного объекта без гонки на этой платформе",
    })
}

#[cfg(target_os = "linux")]
fn set_permissions_linux_checked(
    expected: &crate::ops::Snapshot,
    perms: Perms,
    before_open: impl FnOnce(),
) -> Result<(), FsError> {
    change_permissions_linux_checked(expected, before_open, |_| perms)
}

/// Вычислять изменение readonly из прав самого удерживаемого объекта, а не по имени.
#[cfg(target_os = "linux")]
pub(crate) fn set_readonly_confirmed(
    expected: &crate::ops::Snapshot,
    readonly: bool,
) -> Result<(), FsError> {
    change_permissions_linux_checked(
        expected,
        || {},
        |current| Perms {
            mode: if readonly {
                current.mode & !0o222
            } else {
                current.mode | 0o200
            },
        },
    )
}

#[cfg(target_os = "linux")]
fn change_permissions_linux_checked(
    expected: &crate::ops::Snapshot,
    before_open: impl FnOnce(),
    change: impl FnOnce(Perms) -> Perms,
) -> Result<(), FsError> {
    use rustix::fs::{self, AtFlags, Mode, OFlags};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    let path = &expected.path;
    if expected.is_symlink {
        return Err(FsError::SymlinkAttributes {
            path: path.to_path_buf(),
        });
    }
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
    if opened.file_type().is_symlink()
        || !expected.same_element(&crate::ops::snapshot_from_metadata(path, &opened))
        || !expected.still_same()
    {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let perms = change(Perms {
        mode: opened.permissions().mode() & 0o777,
    });
    let proc = fs::open(
        "/proc/self/fd",
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(err)?;
    if fs::fstatfs(&proc).map_err(err)?.f_type as u64 != 0x9fa0 {
        return Err(FsError::Unsupported {
            what: "нет проверенного procfs для изменения прав",
        });
    }
    fs::chmodat(
        &proc,
        handle.as_raw_fd().to_string().as_str(),
        Mode::from_raw_mode(perms.mode & 0o777),
        AtFlags::empty(),
    )
    .map_err(err)?;
    if !expected.still_same() {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "права изменены у открытого объекта, но имя изменилось; проверьте оба пути"
                .to_string(),
        });
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn set_permissions_by_path(path: &Path, perms: Perms) -> Result<(), FsError> {
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && metadata.file_type().is_symlink()
    {
        return Err(FsError::SymlinkAttributes {
            path: path.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = perms.mode & 0o777;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|error| FsError::from_io(&error, path))
    }
    #[cfg(windows)]
    {
        let mut permissions = std::fs::metadata(path)
            .map_err(|error| FsError::from_io(&error, path))?
            .permissions();
        permissions.set_readonly(perms.mode & 0b010 == 0);
        std::fs::set_permissions(path, permissions).map_err(|error| FsError::from_io(&error, path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-link-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    #[test]
    fn the_shortcut_name_keeps_the_extension() {
        assert_eq!(
            shortcut_name(Path::new("/tmp/отчёт.txt")),
            "отчёт - ярлык.txt"
        );
        assert_eq!(shortcut_name(Path::new("/tmp/README")), "README - ярлык");
    }

    #[test]
    fn permission_labels_round_trip() {
        let perms = Perms::parse("rwxr-xr-x").expect("права");
        assert_eq!(perms.mode, 0o755);
        assert_eq!(perms.octal(), "755");
        assert_eq!(perms.label(), "rwxr-xr-x");
        assert_eq!(
            Perms::parse("644").map(|p| p.label()),
            Some("rw-r--r--".into())
        );
        assert!(Perms::parse("rwx").is_none());
        assert!(Perms::parse("888").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_shortcut_points_at_the_file_and_permissions_change() {
        let dir = dir("unix");
        let target = dir.join("report.txt");
        std::fs::write(&target, b"x").expect("файл");
        let link = create_shortcut(&target, &dir).expect("ярлык");
        assert_eq!(link.file_name().unwrap(), "report - ярлык.txt");
        let metadata = std::fs::symlink_metadata(&link).expect("ярлык на диске");
        assert!(metadata.file_type().is_symlink(), "это ссылка");
        assert_eq!(std::fs::read(&link).expect("через ярлык"), b"x");
        // Вторая попытка — отказ, а не замена.
        assert!(matches!(
            create_shortcut(&target, &dir),
            Err(FsError::AlreadyExists { .. })
        ));

        let perms = Perms::parse("600").expect("права");
        set_permissions(&target, perms).expect("сменили");
        assert_eq!(permissions(&target).map(Perms::octal), Some("600".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn permissions_do_not_follow_a_symlink_substituted_before_open() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = dir("permissions-swap");
        let selected = dir.join("selected");
        let saved = dir.join("saved");
        let foreign = dir.join("foreign");
        std::fs::write(&selected, b"selected").unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o600)).unwrap();
        let result = set_permissions_linux_with(&selected, Perms { mode: 0o777 }, || {
            std::fs::rename(&selected, &saved).unwrap();
            symlink(&foreign, &selected).unwrap();
        });
        assert!(matches!(result, Err(FsError::ElementChanged { .. })));
        assert_eq!(
            std::fs::metadata(&foreign).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(saved).unwrap(), b"selected");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_target_has_no_shortcut() {
        let dir = dir("missing");
        let ghost = dir.join("ghost.txt");
        assert!(matches!(
            create_shortcut(&ghost, &dir),
            Err(FsError::NotFound { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
