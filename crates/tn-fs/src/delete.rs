//! Рекурсивное окончательное удаление по закреплённым дескрипторам.
//!
//! Почему так, а не `remove_dir_all`: Linux сначала переносит выбранный корень в соседний
//! приватный каталог 0700 (`remove_one_checked_linux_with`) и сверяет его личность уже там.
//! Здесь дерево обходится от закреплённых дескрипторов:
//!
//! * открываем каталоги `openat` с `O_NOFOLLOW`, поэтому симлинк на каталог удаляется как ссылка,
//!   а не разворачивается;
//! * состав каждого каталога снимается один раз, **до** обхода: имена, добавленные позже, не
//!   обрабатываются, и `rmdir` на них отказывает;
//! * перед снятием вложенный объект закрепляется дескриптором (`O_PATH | O_NOFOLLOW` для листа),
//!   имя атомарно переносится `renameat2(NOREPLACE)` в соседний приватный каталог 0700, а личность
//!   перенесённой записи сверяется с закреплённым объектом до `unlinkat`/`rmdir`; последующий
//!   `unlinkat(stage_fd, name)` всё ещё выбирает текущую запись по имени, поэтому same-UID подмена
//!   между сравнением и удалением не закрыта. Контрпримеры для обычного и уже карантинированного
//!   имени находятся в `ops::tests::directory_fd_and_open_file_do_not_make_unlinkat_identity_checked`
//!   и `ops::tests::quarantined_name_can_be_replaced_after_identity_check_before_unlinkat`;
//! * cleanup приватного stage тоже завершается `unlinkat(parent, name, REMOVEDIR)` после сравнения
//!   inode. Тест `ops::tests::rmdir_by_name_can_remove_a_replacement_empty_stage_after_identity_check`
//!   показывает, что процесс того же UID может подменить имя между сравнением и вызовом: будет
//!   снята новая пустая папка. Непустая замена остаётся из-за `ENOTEMPTY`, но `0700` не изолирует
//!   от того же UID или процесса с доступом через уже открытый дескриптор; это не граница защиты
//!   от процессов с теми же правами;
//! * отмена и ошибка не объявляются успехом: возвращается `Partial`/`Canceled` с числом снятого
//!   и именами оставшегося дерева/служебного места.
//!
//! Аварийный `.tn-delete-stage-*` может остаться внутри дерева; автоматического восстановления
//! нет. Остаточные пределы и модель доверенного каталога описаны в `FS-SAFETY.md` §7.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, RenameFlags};
use rustix::io::Errno;

use crate::error::FsError;
use crate::ops::Control;

/// Предел вложенности: дерево глубже человеку не нужно, а рекурсия обязана кончиться.
pub(crate) const MAX_DEPTH: usize = 512;

/// Предел имён одного каталога: состав снимается списком до обхода, и без
/// потолка папка на миллион имён съедала память до первой проверки отмены.
const MAX_NAMES_PER_DIR: usize = 100_000;

static NEXT_PRIVATE_STAGE: AtomicU64 = AtomicU64::new(0);

/// Сколько записей снято. Считается по вложенным элементам; сам выбранный каталог считает
/// вызывающий, как и раньше.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Removed {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
}

/// Итог неудачного или неполного удаления: сделанное названо, а не спрятано.
#[derive(Debug)]
pub(crate) enum Failure {
    /// Часть дерева снята, часть осталась; `error` объясняет, на чём встали.
    Partial {
        error: Box<FsError>,
        removed: Removed,
        leftovers: Vec<PathBuf>,
    },
    /// Отменили посреди дерева: снятое перечислено, остальное названо.
    Canceled {
        removed: Removed,
        leftovers: Vec<PathBuf>,
    },
}

/// Удалить каталог `name` внутри закреплённого `parent` со всем содержимым.
///
/// `name` уже должен быть перенесён вызывающим в приватный staging-каталог.
/// `display` — исходный путь только для сообщений; по нему ничего не открывается.
pub(crate) fn remove_tree(
    parent: &std::fs::File,
    name: &OsStr,
    display: &Path,
    control: &dyn Control,
) -> Result<Removed, Failure> {
    remove_tree_inner(parent, name, display, control, || {})
}

/// Детерминированный seam для регрессии подмены вложенного имени после `statat`.
#[cfg(test)]
pub(crate) fn remove_tree_with(
    parent: &std::fs::File,
    name: &OsStr,
    display: &Path,
    control: &dyn Control,
    before_quarantine: impl FnMut(),
) -> Result<Removed, Failure> {
    remove_tree_inner(parent, name, display, control, before_quarantine)
}

fn remove_tree_inner(
    parent: &std::fs::File,
    name: &OsStr,
    display: &Path,
    control: &dyn Control,
    mut before_quarantine: impl FnMut(),
) -> Result<Removed, Failure> {
    let root = std::fs::File::from(
        match rustix::fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(error) => {
                return Err(Failure::Partial {
                    error: Box::new(io_error(error, display)),
                    removed: Removed::default(),
                    leftovers: vec![display.to_path_buf()],
                });
            }
        },
    );
    let mut walk = Walk {
        control,
        before_quarantine: &mut before_quarantine,
        removed: Removed::default(),
        leftovers: Vec::new(),
        canceled: false,
    };
    let inside = walk.walk(&root, display, 0);
    drop(root);
    match inside {
        Err(error) => Err(Failure::Partial {
            error: Box::new(error),
            removed: walk.removed,
            leftovers: walk.leftovers,
        }),
        Ok(()) if walk.canceled => Err(Failure::Canceled {
            removed: walk.removed,
            leftovers: walk.leftovers,
        }),
        Ok(()) => {
            // Каталог снят изнутри; если появился новый ребёнок — он остался, и это не успех.
            match rustix::fs::unlinkat(parent, name, AtFlags::REMOVEDIR) {
                Ok(()) => Ok(walk.removed),
                Err(Errno::NOENT) => Ok(walk.removed),
                Err(Errno::NOTEMPTY) => {
                    let mut leftovers = walk.leftovers;
                    leftovers.push(display.to_path_buf());
                    Err(Failure::Partial {
                        error: Box::new(FsError::Io {
                            path: Some(display.to_path_buf()),
                            message: "каталог не пуст: пока удаляли, в нём появились новые записи; они не тронуты".to_string(),
                        }),
                        removed: walk.removed,
                        leftovers,
                    })
                }
                Err(error) => Err(Failure::Partial {
                    error: Box::new(io_error(error, display)),
                    removed: walk.removed,
                    leftovers: vec![display.to_path_buf()],
                }),
            }
        }
    }
}

struct Walk<'a> {
    control: &'a dyn Control,
    before_quarantine: &'a mut dyn FnMut(),
    removed: Removed,
    leftovers: Vec<PathBuf>,
    canceled: bool,
}

struct PrivateStage {
    name: OsString,
    fd: std::fs::File,
}

impl Walk<'_> {
    /// Снять содержимое открытого каталога. Сам каталог снимает вызывающий: он держит его имя.
    fn walk(&mut self, dir: &std::fs::File, display: &Path, depth: usize) -> Result<(), FsError> {
        if depth >= MAX_DEPTH {
            self.leftovers.push(display.to_path_buf());
            return Err(FsError::Io {
                path: Some(display.to_path_buf()),
                message: format!("вложенность глубже {MAX_DEPTH} уровней: удаление остановлено"),
            });
        }
        // Снимок имён ограничивает обход: поздние новые имена этим проходом не обрабатываются.
        let names = match read_names(dir, display) {
            Ok(names) => names,
            Err(error) => {
                self.leftovers.push(display.to_path_buf());
                return Err(error);
            }
        };
        if names.is_empty() {
            return Ok(());
        }
        let stage = match create_private_stage(dir, display, &names) {
            Ok(stage) => stage,
            Err(error) => {
                self.leftovers.push(display.to_path_buf());
                return Err(error);
            }
        };

        let result = self.walk_names(dir, &stage, display, depth, &names);
        if let Err(cleanup) = remove_empty_private_stage(dir, &stage, display) {
            // При непустом/переименованном stage оставляем его, не трогая неизвестные записи.
            self.leftovers.push(display.join(&stage.name));
            if result.is_ok() {
                return Err(cleanup);
            }
        }
        result
    }

    fn walk_names(
        &mut self,
        dir: &std::fs::File,
        stage: &PrivateStage,
        display: &Path,
        depth: usize,
        names: &[OsString],
    ) -> Result<(), FsError> {
        for (index, name) in names.iter().enumerate() {
            if self.control.is_cancelled() {
                self.canceled = true;
                for rest in &names[index..] {
                    self.leftovers.push(display.join(rest));
                }
                return Ok(());
            }
            let child = display.join(name);
            let stat = match rustix::fs::statat(dir, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                // Имени уже нет — записывать нечего и нечего терять.
                Err(Errno::NOENT) => continue,
                Err(error) => {
                    self.leftovers.push(child);
                    return Err(io_error(error, display));
                }
            };
            if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                let opened = match rustix::fs::openat(
                    dir,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map(std::fs::File::from)
                {
                    Ok(fd) => fd,
                    Err(Errno::NOENT) => continue,
                    Err(error) => {
                        self.leftovers.push(child);
                        return Err(io_error(error, display));
                    }
                };
                let opened_stat = match rustix::fs::fstat(&opened) {
                    Ok(now) => now,
                    Err(error) => {
                        self.leftovers.push(child.clone());
                        return Err(io_error(error, &child));
                    }
                };
                if !same_entry(&opened_stat, &stat) {
                    self.leftovers.push(child.clone());
                    return Err(FsError::ElementChanged { path: child });
                }
                let inside = self.walk(&opened, &child, depth + 1);
                inside?;
                if self.canceled {
                    self.leftovers.push(child);
                    for rest in &names[index + 1..] {
                        self.leftovers.push(display.join(rest));
                    }
                    return Ok(());
                }

                (self.before_quarantine)();
                if let Err(error) =
                    quarantine_entry(dir, stage, name.as_os_str(), &opened_stat, &child)
                {
                    self.leftovers.push(child);
                    return Err(error);
                }
                match rustix::fs::unlinkat(&stage.fd, name.as_os_str(), AtFlags::REMOVEDIR) {
                    Ok(()) => self.removed.dirs += 1,
                    Err(Errno::NOTEMPTY) => {
                        self.leftovers.push(child.clone());
                        return Err(FsError::Io {
                            path: Some(child),
                            message: "каталог изменился после обхода и остался в служебном месте; новые записи не тронуты".to_string(),
                        });
                    }
                    Err(error) => {
                        self.leftovers.push(child);
                        return Err(io_error(error, display));
                    }
                }
                drop(opened);
            } else {
                let opened = match rustix::fs::openat(
                    dir,
                    name,
                    OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map(std::fs::File::from)
                {
                    Ok(fd) => fd,
                    Err(error) => {
                        self.leftovers.push(child.clone());
                        return Err(io_error(error, &child));
                    }
                };
                let opened_stat = match rustix::fs::fstat(&opened) {
                    Ok(now) => now,
                    Err(error) => {
                        self.leftovers.push(child.clone());
                        return Err(io_error(error, &child));
                    }
                };
                if !same_entry(&opened_stat, &stat) {
                    self.leftovers.push(child.clone());
                    return Err(FsError::ElementChanged { path: child });
                }
                (self.before_quarantine)();
                if let Err(error) =
                    quarantine_entry(dir, stage, name.as_os_str(), &opened_stat, &child)
                {
                    self.leftovers.push(child);
                    return Err(error);
                }
                match rustix::fs::unlinkat(&stage.fd, name.as_os_str(), AtFlags::empty()) {
                    Ok(()) => {
                        self.removed.files += 1;
                        self.removed.bytes += stat.st_size as u64;
                    }
                    Err(error) => {
                        self.leftovers.push(child.clone());
                        return Err(io_error(error, &child));
                    }
                }
                drop(opened);
            }
        }
        Ok(())
    }
}

fn create_private_stage(
    dir: &std::fs::File,
    display: &Path,
    reserved_names: &[OsString],
) -> Result<PrivateStage, FsError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let io_error = |error: Errno| std::io::Error::from_raw_os_error(error.raw_os_error());
    for _ in 0..64 {
        let sequence = NEXT_PRIVATE_STAGE.fetch_add(1, Ordering::Relaxed);
        let name = OsString::from(format!(
            ".tn-delete-stage-{}-{sequence}",
            std::process::id()
        ));
        if reserved_names.iter().any(|reserved| reserved == &name) {
            continue;
        }
        match rustix::fs::mkdirat(dir, name.as_os_str(), Mode::from_raw_mode(0o700)) {
            Ok(()) => {}
            Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(FsError::from_io(&io_error(error), display)),
        }

        let fd = match rustix::fs::openat(
            dir,
            name.as_os_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => std::fs::File::from(fd),
            Err(error) => return Err(FsError::from_io(&io_error(error), display)),
        };
        let metadata = fd
            .metadata()
            .map_err(|error| FsError::from_io(&error, display))?;
        if !metadata.is_dir() || metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(FsError::ElementChanged {
                path: display.to_path_buf(),
            });
        }
        // Umask не должен случайно сделать stage недоступным самому удалению.
        fd.set_permissions(std::fs::Permissions::from_mode(0o700))
            .map_err(|error| FsError::from_io(&error, display))?;
        let metadata = fd
            .metadata()
            .map_err(|error| FsError::from_io(&error, display))?;
        if !metadata.is_dir()
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.permissions().mode() & 0o777 != 0o700
        {
            return Err(FsError::ElementChanged {
                path: display.to_path_buf(),
            });
        }
        let held =
            rustix::fs::fstat(&fd).map_err(|error| FsError::from_io(&io_error(error), display))?;
        let named = rustix::fs::statat(dir, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| FsError::from_io(&io_error(error), display))?;
        if !same_entry(&held, &named) {
            return Err(FsError::ElementChanged {
                path: display.to_path_buf(),
            });
        }
        return Ok(PrivateStage { name, fd });
    }
    Err(FsError::Io {
        path: Some(display.to_path_buf()),
        message: "не удалось создать приватное место для безопасного удаления".to_string(),
    })
}

/// Перенести запись в закреплённый приватный stage и сверить inode уже после rename.
fn quarantine_entry(
    parent: &std::fs::File,
    stage: &PrivateStage,
    name: &OsStr,
    expected: &rustix::fs::Stat,
    display: &Path,
) -> Result<(), FsError> {
    match rustix::fs::renameat_with(parent, name, &stage.fd, name, RenameFlags::NOREPLACE) {
        Ok(()) => {}
        Err(Errno::NOENT) => {
            return Err(FsError::ElementChanged {
                path: display.to_path_buf(),
            });
        }
        Err(error) => return Err(io_error(error, display)),
    }

    let moved = match rustix::fs::statat(&stage.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) => {
            let failure = io_error(error, display);
            return match rustix::fs::renameat_with(
                &stage.fd,
                name,
                parent,
                name,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => Err(failure),
                Err(restore) => Err(FsError::Io {
                    path: Some(display.to_path_buf()),
                    message: format!(
                        "после карантинного переноса запись не прочитана ({failure}); безопасное возвращение не удалось ({}), проверьте скрытый .tn-delete-stage-*",
                        restore.raw_os_error()
                    ),
                }),
            };
        }
    };
    if same_entry(&moved, expected) {
        return Ok(());
    }

    match rustix::fs::renameat_with(&stage.fd, name, parent, name, RenameFlags::NOREPLACE) {
        Ok(()) => Err(FsError::ElementChanged {
            path: display.to_path_buf(),
        }),
        Err(error) => Err(FsError::Io {
            path: Some(display.to_path_buf()),
            message: format!(
                "после карантинного переноса обнаружена подмена; запись оставлена в скрытом .tn-delete-stage-* (не удалось вернуть без перезаписи: {})",
                error.raw_os_error()
            ),
        }),
    }
}

fn remove_empty_private_stage(
    parent: &std::fs::File,
    stage: &PrivateStage,
    display: &Path,
) -> Result<(), FsError> {
    let held = rustix::fs::fstat(&stage.fd).map_err(|error| io_error(error, display))?;
    let named = rustix::fs::statat(parent, stage.name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|error| io_error(error, display))?;
    if !same_entry(&held, &named) {
        return Err(FsError::ElementChanged {
            path: display.to_path_buf(),
        });
    }
    rustix::fs::unlinkat(parent, stage.name.as_os_str(), AtFlags::REMOVEDIR)
        .map_err(|error| io_error(error, display))
}

fn same_entry(left: &rustix::fs::Stat, right: &rustix::fs::Stat) -> bool {
    left.st_dev == right.st_dev
        && left.st_ino == right.st_ino
        && FileType::from_raw_mode(left.st_mode) == FileType::from_raw_mode(right.st_mode)
}

fn read_names(dir: &std::fs::File, display: &Path) -> Result<Vec<OsString>, FsError> {
    read_names_with_limit(dir, display, MAX_NAMES_PER_DIR)
}

fn read_names_with_limit(
    dir: &std::fs::File,
    display: &Path,
    limit: usize,
) -> Result<Vec<OsString>, FsError> {
    let mut reader = Dir::read_from(dir).map_err(|error| io_error(error, display))?;
    let mut names = Vec::new();
    while let Some(entry) = reader.read() {
        let entry = entry.map_err(|error| io_error(error, display))?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        // readdir отдаёт «.» и «..»; descend в них — это бесконечный обход самого себя.
        if name == "." || name == ".." {
            continue;
        }
        names.push(name.to_os_string());
        if names.len() > limit {
            return Err(FsError::Io {
                path: Some(display.to_path_buf()),
                message: format!(
                    "в каталоге больше {limit} имён: удаление остановлено, остаток не тронут"
                ),
            });
        }
    }
    Ok(names)
}

fn io_error(error: Errno, path: &Path) -> FsError {
    let io = std::io::Error::from_raw_os_error(error.raw_os_error());
    FsError::from_io(&io, path)
}

#[cfg(test)]
mod read_names_tests {
    use super::read_names_with_limit;

    #[test]
    fn read_names_stops_at_the_budget_instead_of_collecting_forever() {
        let dir = std::env::temp_dir().join(format!("tn-delete-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        for index in 0..3 {
            std::fs::write(dir.join(format!("f{index}")), b"x").expect("файл");
        }
        let fd = std::fs::File::open(&dir).expect("открыть каталог");
        let names = read_names_with_limit(&fd, &dir, 3).expect("в пределах бюджета");
        assert_eq!(names.len(), 3);
        let refused = read_names_with_limit(&fd, &dir, 2);
        assert!(refused.is_err(), "сверх бюджета — отказ, а не список: {refused:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
