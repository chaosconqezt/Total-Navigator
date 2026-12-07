//! Настройки на диске: единственное место, где программа пишет свои файлы.
//! Путь один: `$TN_CONFIG_DIR`; на Windows — `%APPDATA%\total-navigator` (или `%USERPROFILE%`
//! при отсутствии `APPDATA`); затем `$XDG_CONFIG_HOME/total-navigator`, затем
//! `$HOME/.config/total-navigator` (вне Windows также `%USERPROFILE%`, если нет `HOME`).
//! Пути должны быть абсолютными; если подходящего пользовательского каталога нет, запись
//! отказывает, а не уходит в общий temp или текущий каталог. Изменение настроек использует
//! временный файл и публикацию без замены; прежняя версия сохраняется в резерве и называется в
//! предупреждении.

use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Key/config documents are normally kilobytes; 1 MiB leaves ample room for extensions while
/// bounding an accidentally selected or hostile input.
const CONFIG_READ_LIMIT: u64 = 1024 * 1024;

/// Каталог настроек. Не создаётся: создаст `write`.
/// Если нет ни одного пользовательского каталога, отказываем, а не пишем постоянные данные
/// приложения в общий системный temp.
pub fn dir() -> Result<PathBuf, FsError> {
    dir_from(|name| std::env::var_os(name))
}

/// Каталог настроек по значениям переменных окружения.
/// Без `#[cfg]` и без чтения окружения — чтобы правила проверялись тестом на любой системе. Windows
/// не знает `HOME` и `XDG_CONFIG_HOME`: прежний fallback в системный temp мог следовать по заранее
/// созданной чужой папке или symlink.
fn dir_from(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, FsError> {
    if let Some(dir) = env("TN_CONFIG_DIR") {
        return absolute_config_dir("TN_CONFIG_DIR", dir, &[]);
    }
    if cfg!(windows) {
        // `%APPDATA%` — то же место, куда пишут настройки программы Windows.
        if let Some(dir) = env("APPDATA") {
            return absolute_config_dir("APPDATA", dir, &["total-navigator"]);
        }
        if let Some(profile) = env("USERPROFILE") {
            return absolute_config_dir(
                "USERPROFILE",
                profile,
                &["AppData", "Roaming", "total-navigator"],
            );
        }
    }
    if let Some(dir) = env("XDG_CONFIG_HOME") {
        return absolute_config_dir("XDG_CONFIG_HOME", dir, &["total-navigator"]);
    }
    if let Some(home) = env("HOME") {
        return absolute_config_dir("HOME", home, &[".config", "total-navigator"]);
    }
    if let Some(profile) = env("USERPROFILE") {
        return absolute_config_dir("USERPROFILE", profile, &[".config", "total-navigator"]);
    }
    Err(FsError::Io {
        path: None,
        message: "нет пользовательского каталога настроек; задайте TN_CONFIG_DIR, APPDATA, XDG_CONFIG_HOME, HOME или USERPROFILE".to_string(),
    })
}

fn absolute_config_dir(
    variable: &str,
    value: std::ffi::OsString,
    components: &[&str],
) -> Result<PathBuf, FsError> {
    let mut path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(FsError::Io {
            path: Some(path),
            message: format!("{variable} должен содержать абсолютный путь"),
        });
    }
    for component in components {
        path.push(component);
    }
    Ok(path)
}

/// Путь файла настроек клавиш.
pub fn keys_path() -> Result<PathBuf, FsError> {
    keys_path_from(|name| std::env::var_os(name))
}

fn keys_path_from(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<PathBuf, FsError> {
    Ok(dir_from(env)?.join("keys.conf"))
}

/// Путь файла выбора темы (`light`/`dark`/`system` одной строкой).
/// Файл может отсутствовать: тогда действует умолчание оболочки.
pub fn theme_path() -> Result<PathBuf, FsError> {
    Ok(dir()?.join("theme.conf"))
}

/// Прочитать файл, если он есть. Отсутствие файла — не ошибка: это умолчания.
pub fn read(path: &Path) -> Result<Option<String>, FsError> {
    match crate::ops::read_regular_text_bounded(path, CONFIG_READ_LIMIT) {
        Ok(text) => Ok(Some(text)),
        Err(FsError::NotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Запись конфигурации без обычного `rename`, заменяющего произвольное имя.
/// Успех возвращает предупреждения о резерве или сохранённом временном имени. Конечный
/// каталог проверяется как доверенный (R12): предки не проверяются, иначе
/// конфиги в `/tmp` и общих каталогах не работали бы; сверка и перенос не атомарны.
pub fn write(path: &Path, text: &str) -> Result<Vec<String>, FsError> {
    write_with(path, text, |_| {}, true)
}

/// Записать только отсутствующий файл: занятое имя — `AlreadyExists`, публикация
/// без замены. Для снимков каталога: перезапись — отдельная дверь.
pub fn write_new(path: &Path, text: &str) -> Result<Vec<String>, FsError> {
    write_with(path, text, |_| {}, false)
}

fn write_with(
    path: &Path,
    text: &str,
    after_fill: impl FnOnce(&Path),
    overwrite: bool,
) -> Result<Vec<String>, FsError> {
    use std::io::Write;
    let parent = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у файла настроек нет каталога".to_string(),
    })?;
    ensure_config_dir(parent)?;
    let expected = if !overwrite && std::fs::symlink_metadata(path).is_ok() {
        return Err(FsError::AlreadyExists {
            path: path.to_path_buf(),
        });
    } else if overwrite {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => {
                Some(crate::ops::snapshot_from_metadata(path, &metadata))
            }
            Ok(_) => {
                return Err(FsError::Io {
                    path: Some(path.to_path_buf()),
                    message: "настройки: назначение не является обычным файлом".to_string(),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(FsError::from_io(&error, path)),
        }
    } else {
        None
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".to_string());
    let initial = parent.join(format!(".{name}.part.{}", std::process::id()));
    let (spare, mut file) = create_spare(&initial)?;
    let result = (|| -> Result<Vec<String>, FsError> {
        file.write_all(text.as_bytes())
            .map_err(|error| FsError::from_io(&error, &spare))?;
        file.sync_all()
            .map_err(|error| FsError::from_io(&error, &spare))?;
        let metadata = file
            .metadata()
            .map_err(|error| FsError::from_io(&error, &spare))?;
        let written = crate::ops::snapshot_from_metadata(&spare, &metadata);
        drop(file);
        after_fill(&spare);
        if !written.still_same() {
            return Err(FsError::ElementChanged {
                path: spare.clone(),
            });
        }
        let notes = if let Some(expected) = expected.as_ref() {
            if !expected.still_same() {
                return Err(FsError::ElementChanged {
                    path: path.to_path_buf(),
                });
            }
            crate::ops::publish_guarded(&spare, path, Some(expected), Some(&written))?
        } else {
            crate::ops::publish_without_overwrite(&spare, path)?.notes()
        };
        crate::ops::verify_published(&written, path, &notes)?;
        Ok(notes)
    })();
    result.map_err(|cause| FsError::WithTemporary {
        cause: Box::new(cause),
        temporary: spare,
    })
}

/// Конечный каталог настроек как доверенный (R12): существующий обязан быть обычным
/// каталогом (не ссылкой) и пройти проверку владельца/прав; отсутствующий создаётся
/// приватно (`0700` на Unix). Предки не проверяются: `/tmp` и общие
/// родительские каталоги легитимны, а подставленный чужой — именно конечный каталог.
fn ensure_config_dir(parent: &Path) -> Result<(), FsError> {
    match std::fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            check_config_leaf(parent, &metadata)
        }
        Ok(_) => Err(FsError::Io {
            path: Some(parent.to_path_buf()),
            message: "каталог настроек не является обычным каталогом".to_string(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
            // Каталог мог появиться между проверкой и созданием (чужой, ссылка):
            // chmod — только обычному каталогу владельца, иначе отказ.
            let metadata =
                std::fs::symlink_metadata(parent).map_err(|error| FsError::from_io(&error, parent))?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(FsError::Io {
                    path: Some(parent.to_path_buf()),
                    message: "каталог настроек не является обычным каталогом".to_string(),
                });
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                use std::os::unix::fs::PermissionsExt as _;
                if metadata.uid() != rustix::process::geteuid().as_raw() {
                    return Err(FsError::Io {
                        path: Some(parent.to_path_buf()),
                        message: "каталог настроек принадлежит другому пользователю".to_string(),
                    });
                }
                // Созданный каталог — только наш и только для нас: режим мог оказаться
                // шире из-за umask.
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                    .map_err(|error| FsError::from_io(&error, parent))?;
            }
            Ok(())
        }
        Err(error) => Err(FsError::from_io(&error, parent)),
    }
}

#[cfg(unix)]
fn check_config_leaf(parent: &Path, metadata: &std::fs::Metadata) -> Result<(), FsError> {
    use std::os::unix::fs::MetadataExt as _;
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(FsError::Io {
            path: Some(parent.to_path_buf()),
            message: "каталог настроек принадлежит другому пользователю".to_string(),
        });
    }
    if metadata.mode() & 0o022 != 0 {
        return Err(FsError::Io {
            path: Some(parent.to_path_buf()),
            message: "каталог настроек доступен на запись другим пользователям".to_string(),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_config_leaf(_parent: &Path, _metadata: &std::fs::Metadata) -> Result<(), FsError> {
    Ok(())
}

fn create_spare(initial: &Path) -> Result<(PathBuf, std::fs::File), FsError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut candidate = initial.to_path_buf();
    for _ in 0..64 {
        match crate::ops::create_new_private(&candidate, false) {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let mut name = initial.as_os_str().to_os_string();
                name.push(format!("-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
                candidate = PathBuf::from(name);
            }
            Err(error) => return Err(FsError::from_io(&error, &candidate)),
        }
    }
    Err(FsError::Io {
        path: Some(initial.to_path_buf()),
        message: "не удалось занять временное имя настроек".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tn-cfg-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_missing_file_is_the_defaults_not_an_error() {
        let path = scratch("missing").join("keys.conf");
        assert_eq!(read(&path).expect("чтение без ошибки"), None);
    }

    #[test]
    fn configuration_read_accepts_exact_limit_and_refuses_limit_plus_one() {
        let dir = scratch("read-limit");
        std::fs::create_dir_all(&dir).expect("каталог");
        let path = dir.join("keys.conf");
        std::fs::write(&path, vec![b'x'; CONFIG_READ_LIMIT as usize]).expect("точный предел");
        assert_eq!(
            read(&path).expect("ровно лимит").unwrap().len() as u64,
            CONFIG_READ_LIMIT
        );
        std::fs::write(&path, vec![b'x'; CONFIG_READ_LIMIT as usize + 1])
            .expect("предел плюс один");
        let error = read(&path).expect_err("сверх лимита — отказ");
        assert!(error.to_string().contains("предел чтения"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_was_written_is_read_back_and_no_spare_file_is_left() {
        let dir = scratch("roundtrip");
        let path = dir.join("keys.conf");
        write(&path, "copy = ctrl-shift-c\n").expect("запись");
        assert_eq!(
            read(&path).expect("чтение").as_deref(),
            Some("copy = ctrl-shift-c\n")
        );
        assert!(
            !dir.join(".keys.conf.part").exists(),
            "временное имя не должно оставаться рядом"
        );
    }

    #[test]
    fn a_file_with_another_name_does_not_get_a_keys_conf_spare() {
        // `write` пишет любой файл настроек, а временное имя было прибито к
        // `keys.conf`: у чужого имени оставался бы `.keys.conf.part` рядом.
        let dir = scratch("name");
        let path = dir.join("dirs.conf");
        write(&path, "left = /tmp\n").expect("запись");
        let left: Vec<String> = std::fs::read_dir(&dir)
            .expect("каталог")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["dirs.conf".to_string()], "рядом только сам файл");
    }

    #[cfg(unix)]
    #[test]
    fn planted_temporary_symlink_is_not_truncated_or_removed() {
        use std::os::unix::fs::symlink;
        let dir = scratch("planted-spare");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("keys.conf");
        let foreign = dir.join("foreign");
        let spare = dir.join(format!(".keys.conf.part.{}", std::process::id()));
        std::fs::write(&foreign, b"foreign").unwrap();
        symlink(&foreign, &spare).unwrap();
        write(&target, "our config").unwrap();
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&target).unwrap(), b"our config");
        assert!(
            std::fs::symlink_metadata(&spare)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn substituted_spare_is_not_published_or_cleaned_up() {
        use std::os::unix::fs::symlink;
        let dir = scratch("substituted-spare");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("keys.conf");
        let foreign = dir.join("foreign");
        let saved = dir.join("saved");
        std::fs::write(&foreign, b"foreign").unwrap();
        let error = write_with(
            &target,
            "our config",
            |spare| {
                std::fs::rename(spare, &saved).unwrap();
                symlink(&foreign, spare).unwrap();
            },
            true,
        )
        .unwrap_err();
        assert_eq!(error.code(), "element-changed");
        assert!(!target.exists());
        assert!(
            std::fs::symlink_metadata(error.temporary_path().unwrap())
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"our config");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn replacement_leaves_no_previous_config_behind() {
        let dir = scratch("backup");
        let target = dir.join("keys.conf");
        write(&target, "old").unwrap();
        let warnings = write(&target, "new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        // Каталог настроек не засоряется: успешная замена убирает резерв прежней версии.
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "резервов не осталось: {leftovers:?}");
        assert!(warnings.is_empty(), "{warnings:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_world_writable_config_dir_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("world-writable");
        std::fs::create_dir_all(&dir).expect("каталог");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777))
            .expect("режим");
        let error = write(&dir.join("keys.conf"), "x").expect_err("чужой режим — отказ");
        assert!(error.to_string().contains("каталог настроек"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_dir_is_refused_and_a_created_one_is_private() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let base = scratch("leaf-mode");
        let real = base.join("real");
        std::fs::create_dir_all(&real).expect("каталог");
        let link = base.join("link");
        symlink(&real, &link).expect("ссылка");
        let error = write(&link.join("keys.conf"), "x").expect_err("symlink-каталог — отказ");
        assert!(
            error.to_string().contains("не является обычным каталогом"),
            "{error}"
        );

        let fresh = base.join("fresh").join("cfg");
        write(&fresh.join("keys.conf"), "x").expect("создание с приватным режимом");
        let mode = std::fs::metadata(&fresh)
            .expect("каталог создан")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "созданный каталог настроек приватный: {mode:o}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_or_relative_config_environment_refuses_unsafe_fallbacks() {
        let none = |_: &str| None;
        let error = dir_from(none).expect_err("без user dir не пишем в общий temp");
        assert!(
            error
                .to_string()
                .contains("нет пользовательского каталога настроек")
        );

        let root = std::env::current_dir().expect("абсолютный рабочий каталог");
        let xdg_path = root.join("tn-test-xdg");
        let xdg =
            |name: &str| (name == "XDG_CONFIG_HOME").then(|| xdg_path.as_os_str().to_os_string());
        assert_eq!(dir_from(xdg).unwrap(), xdg_path.join("total-navigator"));
        let home_path = root.join("tn-test-home");
        let home = |name: &str| (name == "HOME").then(|| home_path.as_os_str().to_os_string());
        assert_eq!(
            dir_from(home).unwrap(),
            home_path.join(".config").join("total-navigator")
        );
        let override_path = root.join("tn-test-config");
        let override_all = |name: &str| {
            (name == "TN_CONFIG_DIR").then(|| override_path.as_os_str().to_os_string())
        };
        assert_eq!(
            dir_from(override_all).unwrap(),
            override_path,
            "переменная главнее"
        );
        let relative = |name: &str| (name == "TN_CONFIG_DIR").then(|| "relative".into());
        let error = dir_from(relative).expect_err("относительный путь зависит от cwd");
        assert!(error.to_string().contains("абсолютный путь"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_config_path_prefers_appdata_then_userprofile() {
        let root = std::env::current_dir().expect("абсолютный рабочий каталог");
        let appdata_path = root.join("tn-test-appdata");
        let appdata =
            |name: &str| (name == "APPDATA").then(|| appdata_path.as_os_str().to_os_string());
        assert_eq!(
            dir_from(appdata).unwrap(),
            appdata_path.join("total-navigator")
        );

        let profile_path = root.join("tn-test-profile");
        let profile =
            |name: &str| (name == "USERPROFILE").then(|| profile_path.as_os_str().to_os_string());
        assert_eq!(
            dir_from(profile).unwrap(),
            profile_path
                .join("AppData")
                .join("Roaming")
                .join("total-navigator")
        );
    }

    #[test]
    fn the_keys_path_uses_the_injected_environment_without_mutating_process_state() {
        let override_path = std::env::current_dir()
            .expect("абсолютный рабочий каталог")
            .join("tn-test-config");
        let env = |name: &str| {
            (name == "TN_CONFIG_DIR").then(|| override_path.as_os_str().to_os_string())
        };
        assert_eq!(
            keys_path_from(env).unwrap(),
            override_path.join("keys.conf")
        );
    }
}
