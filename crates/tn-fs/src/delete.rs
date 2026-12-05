//! Рекурсивное окончательное удаление по закреплённым дескрипторам (`FM-092`).
//!
//! Почему так, а не `remove_dir_all`: в `FS-SAFETY.md` уже принято, что удаление не должно
//! следовать за родителем, подменённым после проверки. Одиночное удаление закрепляет каталог
//! дескриптором (`remove_one_checked_linux_with`); здесь тот же приём применяется к дереву:
//!
//! * обходим только открытые каталоги (`openat` с `O_NOFOLLOW` от закреплённого родителя),
//!   поэтому симлинк на каталог удаляется как ссылка, а не разворачивается;
//! * состав каждого каталога снимается один раз, **до** удаления: удаляем ровно то, что видели.
//!   Запись, появившаяся позже, не трогается — она останется, и `rmdir` на ней честно откажет;
//! * запись, подменённая между `statat` и системным вызовом, не удаляется: сверяем `dev`+`ino`
//!   открытого дескриптора с тем, что видели;
//! * отмена и ошибка не объявляются успехом: возвращается `Partial`/`Canceled` с числом снятого
//!   и именами того, что осталось.
//!
//! Чего это **не** даёт: `unlinkat` всё ещё не условен по inode — между сверкой и вызовом имя
//! может быть подменено некооперативным процессом. Это тот же предел, что у одиночного удаления,
//! и он назван в `FS-SAFETY.md`. Атомарного «снять, если это тот объект» в Unix нет.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;

use crate::error::FsError;
use crate::ops::Control;

/// Предел вложенности: дерево глубже человеку не нужно, а рекурсия обязана кончиться.
pub(crate) const MAX_DEPTH: usize = 512;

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
/// `display` — путь для сообщений; по нему ничего не открывается.
pub(crate) fn remove_tree(
    parent: &std::fs::File,
    name: &OsStr,
    display: &Path,
    control: &dyn Control,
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
    removed: Removed,
    leftovers: Vec<PathBuf>,
    canceled: bool,
}

impl Walk<'_> {
    /// Снять содержимое открытого каталога. Сам каталог снимает вызывающий: он держит его имя.
    fn walk(&mut self, dir: &std::fs::File, display: &Path, depth: usize) -> Result<(), FsError> {
        if depth >= MAX_DEPTH {
            return Err(FsError::Io {
                path: Some(display.to_path_buf()),
                message: format!("вложенность глубже {MAX_DEPTH} уровней: удаление остановлено"),
            });
        }
        // Состав снимается один раз и до удаления: это и есть «удаляем то, что видели».
        let names = read_names(dir, display)?;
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
                self.descend(dir, name, &child, &stat, depth)?;
            } else {
                let flags = AtFlags::empty();
                match rustix::fs::unlinkat(dir, name.as_os_str(), flags) {
                    Ok(()) => {
                        self.removed.files += 1;
                        self.removed.bytes += stat.st_size as u64;
                    }
                    Err(Errno::NOENT) => {}
                    Err(error) => {
                        self.leftovers.push(child);
                        return Err(io_error(error, display));
                    }
                }
            }
        }
        Ok(())
    }

    fn descend(
        &mut self,
        dir: &std::fs::File,
        name: &OsStr,
        child: &Path,
        seen: &rustix::fs::Stat,
        depth: usize,
    ) -> Result<(), FsError> {
        let opened = match rustix::fs::openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(std::fs::File::from)
        {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(()),
            Err(_) => {
                // Между statat и openat имя перестало быть каталогом (или перестало открываться).
                self.leftovers.push(child.to_path_buf());
                return Ok(());
            }
        };
        // Закрепили — сверяем: тот ли это каталог, который видели.
        let matches = rustix::fs::fstat(&opened)
            .is_ok_and(|now| now.st_dev == seen.st_dev && now.st_ino == seen.st_ino);
        if !matches {
            self.leftovers.push(child.to_path_buf());
            return Ok(());
        }
        let inside = self.walk(&opened, child, depth + 1);
        drop(opened);
        inside?;
        if self.canceled {
            self.leftovers.push(child.to_path_buf());
            return Ok(());
        }
        match rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR) {
            Ok(()) => self.removed.dirs += 1,
            Err(Errno::NOENT) => {}
            // Каталог наполнился после снятия состава — остаётся целиком и называется.
            Err(Errno::NOTEMPTY) => self.leftovers.push(child.to_path_buf()),
            Err(error) => {
                self.leftovers.push(child.to_path_buf());
                return Err(io_error(error, child));
            }
        }
        Ok(())
    }
}

fn read_names(dir: &std::fs::File, display: &Path) -> Result<Vec<OsString>, FsError> {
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
    }
    Ok(names)
}

fn io_error(error: Errno, path: &Path) -> FsError {
    let io = std::io::Error::from_raw_os_error(error.raw_os_error());
    FsError::from_io(&io, path)
}
