//! Атрибуты файла: на Windows — четыре бита Total Commander, на Unix — права.
//!
//! Источник формы — первая версия (`fm-core/src/attributes.rs`): маски совпадают с
//! `FILE_ATTRIBUTE_*`, порядок строк в диалоге — «только чтение, скрытый, системный,
//! архивный». Логика записи переписана под наши `FsError`: на Unix атрибутов, кроме
//! «только чтение», нет, и это **сказано ошибкой**, а не молчанием.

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

    /// Строка диалога: четыре позиции, выключенный атрибут — `-` (`r--a`).
    ///
    /// Позиции фиксированы: человек правит строку как таблицу, а не как набор букв,
    /// поэтому `rhsa` и `-h--` читаются с одного места.
    pub fn label(&self) -> String {
        let flags = [self.readonly, self.hidden, self.system, self.archive];
        Self::LETTERS
            .iter()
            .zip(flags)
            .map(|(letter, on)| if on { *letter } else { '-' })
            .collect()
    }

    /// Разбор строки диалога: буквы `r/h/s/a` в любом порядке, `-` и пробелы — «выключено».
    ///
    /// Неизвестная буква — `None`: молча проигнорированная опечатка означала бы, что
    /// человек нажал «ОК» и получил не то, что написал.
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

/// Что диалог показывает сейчас: на Windows — буквы атрибутов, на Unix — права.
pub fn current_text(path: &Path) -> Result<String, FsError> {
    #[cfg(windows)]
    {
        return Ok(read_windows(path)?.label());
    }
    #[cfg(unix)]
    {
        return crate::link::permissions(path)
            .map(|perms| perms.label())
            .ok_or_else(|| FsError::NotFound {
                path: path.to_path_buf(),
            });
    }
    #[allow(unreachable_code)]
    Err(FsError::Unsupported { what: "атрибуты" })
}

/// Применить строку из диалога: на Windows — буквы атрибутов, на Unix — права.
pub fn apply_text(path: &Path, text: &str) -> Result<(), FsError> {
    #[cfg(windows)]
    {
        let attributes = Attributes::parse(text).ok_or(FsError::BadAttributes {
            text: text.to_string(),
        })?;
        return write_windows(path, attributes);
    }
    #[cfg(unix)]
    {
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
        return match crate::Perms::parse(text) {
            Some(perms) => crate::link::set_permissions(path, perms),
            None => Err(FsError::BadAttributes {
                text: text.to_string(),
            }),
        };
    }
    #[allow(unreachable_code)]
    Err(FsError::Unsupported { what: "атрибуты" })
}

#[cfg(windows)]
fn read_windows(path: &Path) -> Result<Attributes, FsError> {
    use std::os::windows::fs::MetadataExt as _;
    let metadata = std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    Ok(Attributes::from_mask(metadata.file_attributes()))
}

#[cfg(windows)]
fn write_windows(path: &Path, attributes: Attributes) -> Result<(), FsError> {
    // «Только чтение» ставит `std` (без своих `unsafe` — рабочее пространство
    // запрещает его линтом). Скрытый, системный и архивный `std` ставить не умеет,
    // а Win32 `SetFileAttributesW` требует `unsafe`, поэтому три бита едут через
    // штатный `attrib`. Вызов идёт по действию человека, а не в кадре — цена процесса
    // здесь не важна, важнее отсутствие своего `unsafe` в файловом слое.
    let current = read_windows(path)?;
    if current.readonly != attributes.readonly {
        let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
        let mut permissions = metadata.permissions();
        permissions.set_readonly(attributes.readonly);
        std::fs::set_permissions(path, permissions)
            .map_err(|error| FsError::from_io(&error, path))?;
    }

    // Буквы те же, что в диалоге: `h`, `s`, `a`.
    let mut flags: Vec<String> = Vec::new();
    for (bit, letter) in [(HIDDEN, 'h'), (SYSTEM, 's'), (ARCHIVE, 'a')] {
        let was = current.mask() & bit != 0;
        let want = attributes.mask() & bit != 0;
        if was != want {
            flags.push(format!("{}{letter}", if want { '+' } else { '-' }));
        }
    }
    if flags.is_empty() {
        return Ok(());
    }

    let status = std::process::Command::new("attrib")
        .args(&flags)
        .arg(path)
        .output()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !status.status.success() {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: String::from_utf8_lossy(&status.stdout).trim().to_string(),
        });
    }
    Ok(())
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
            crate::permissions(&file).expect("права").label().starts_with("r--"),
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
