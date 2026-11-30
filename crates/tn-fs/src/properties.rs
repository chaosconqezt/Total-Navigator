//! Метаданные элемента для окна свойств.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::FsError;

/// Тип элемента в терминах окна свойств.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// Полный набор метаданных, который показывает `Alt+Enter`.
#[derive(Clone, Debug)]
pub struct FileProperties {
    pub path: PathBuf,
    pub kind: FileKind,
    pub size: u64,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub readonly: bool,
    /// Windows-атрибуты; на других платформах — `None`.
    pub attributes: Option<u32>,
    /// Права Unix; на других платформах — `None`.
    pub unix_mode: Option<u32>,
    pub link_target: Option<PathBuf>,
}

impl FileProperties {
    pub fn is_dir(&self) -> bool {
        self.kind == FileKind::Directory
    }

    pub fn is_symlink(&self) -> bool {
        self.kind == FileKind::Symlink || self.link_target.is_some()
    }

    #[cfg(target_os = "windows")]
    pub fn attribute(&self, mask: u32) -> bool {
        self.attributes.is_some_and(|value| value & mask != 0)
    }

    #[cfg(not(target_os = "windows"))]
    pub fn attribute(&self, _mask: u32) -> bool {
        false
    }
}

/// Атрибуты Windows, которые показываются в окне свойств.
pub const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
pub const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
pub const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
pub const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Читает метаданные элемента.
///
/// Метаданные снимаются с исходного пути, а не с канонического: `canonicalize`
/// раскрыл бы симлинк, и свойства описывали бы цель, а не саму ссылку.
///
/// В первой версии путь проверялся `Boundary`. У нас граница — панель: путь
/// приходит из уже прочитанного каталога, а имена проверяются до записи
/// (`names::check_*`, инвариант I18). Поэтому проверки здесь нет, но и
/// придумывать её заново не нужно — она стоит там, где путь создаётся.
pub fn read_properties(path: impl AsRef<Path>) -> Result<FileProperties, FsError> {
    let path = path.as_ref();
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    let file_type = metadata.file_type();
    let kind = if file_type.is_symlink() {
        FileKind::Symlink
    } else if file_type.is_dir() {
        FileKind::Directory
    } else if file_type.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    };
    let link_target = if kind == FileKind::Symlink || is_reparse_point(&metadata) {
        std::fs::read_link(path).ok()
    } else {
        None
    };

    Ok(FileProperties {
        path: path.to_path_buf(),
        kind,
        size: metadata.len(),
        created: metadata.created().ok(),
        modified: metadata.modified().ok(),
        accessed: metadata.accessed().ok(),
        readonly: metadata.permissions().readonly(),
        attributes: attributes(&metadata),
        unix_mode: unix_mode(&metadata),
        link_target,
    })
}

#[cfg(target_os = "windows")]
fn attributes(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::windows::fs::MetadataExt;
    Some(metadata.file_attributes())
}

#[cfg(not(target_os = "windows"))]
fn attributes(_metadata: &std::fs::Metadata) -> Option<u32> {
    None
}

#[cfg(unix)]
fn unix_mode(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode())
}

#[cfg(not(unix))]
fn unix_mode(_metadata: &std::fs::Metadata) -> Option<u32> {
    None
}

#[cfg(target_os = "windows")]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(target_os = "windows"))]
fn is_reparse_point(_metadata: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Каталог на тест: у каждого — своё имя, чтобы тесты не делили файлы.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-props-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        dir
    }

    #[test]
    fn a_file_reports_its_size_kind_and_times() {
        let dir = temp_dir("file");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"12345").expect("файл");
        let props = read_properties(&file).expect("свойства");
        assert_eq!(props.kind, FileKind::File);
        assert_eq!(props.size, 5);
        assert!(props.modified.is_some(), "время правки читается");
        assert!(!props.is_symlink());
        assert!(!props.is_dir());
    }

    #[test]
    fn a_directory_is_a_directory_even_when_empty() {
        let dir = temp_dir("dir");
        let inner = dir.join("inner");
        std::fs::create_dir_all(&inner).expect("каталог");
        let props = read_properties(&inner).expect("свойства");
        assert_eq!(props.kind, FileKind::Directory);
        assert!(props.is_dir());
    }

    #[test]
    fn a_missing_path_is_an_error_and_not_zero_bytes() {
        let dir = temp_dir("missing");
        let gone = dir.join("no-such-file");
        assert!(matches!(
            read_properties(&gone),
            Err(FsError::NotFound { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_describes_the_link_and_names_the_target() {
        // `symlink_metadata`, а не `metadata`: иначе свойства описывали бы цель,
        // и «это ссылка» исчезло бы из окна свойств.
        let dir = temp_dir("link");
        let target = dir.join("target.txt");
        std::fs::write(&target, b"x").expect("файл");
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("ссылка");
        let props = read_properties(&link).expect("свойства");
        assert_eq!(props.kind, FileKind::Symlink);
        assert!(props.is_symlink());
        assert_eq!(props.link_target.as_deref(), Some(target.as_path()));
    }

    #[cfg(unix)]
    #[test]
    fn unix_mode_and_readonly_come_from_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let file = dir.join("ro.txt");
        std::fs::write(&file, b"x").expect("файл");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).expect("права");
        let props = read_properties(&file).expect("свойства");
        assert_eq!(props.unix_mode.map(|mode| mode & 0o777), Some(0o444));
        assert!(props.readonly, "режим только для чтения виден");
    }
}
