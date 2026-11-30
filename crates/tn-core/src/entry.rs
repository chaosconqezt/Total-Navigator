//! Элемент списка панели: имя, путь, вид, размер и времена.
//!
//! Имя хранится `OsString` (внутренние пути не обязаны быть UTF-8, инвариант I18),
//! а рядом лежит `display` — потерянная копия для отрисовки и сравнения. Сравнение
//! по `display` — сознательное упрощение M1; на Unix строгое сравнение должно идти
//! по байтам `OsStr`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Вид строки. Порядок вариантов задаёт группировку «папки первыми».
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Parent,
    Dir,
    File,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    name: OsString,
    display: String,
    path: PathBuf,
    kind: EntryKind,
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    hidden: bool,
}

impl FileEntry {
    pub fn new(
        path: PathBuf,
        kind: EntryKind,
        size: u64,
        modified: Option<SystemTime>,
        created: Option<SystemTime>,
    ) -> Self {
        let name = path
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| path.clone().into_os_string());
        let display = name.to_string_lossy().into_owned();
        let hidden = display.starts_with('.') && display != "." && display != "..";
        Self {
            name,
            display,
            path,
            kind,
            size,
            modified,
            created,
            hidden,
        }
    }

    /// Элемент с подписью, отличной от имени файла: так живёт ветка, где в
    /// строке стоит путь от корня (`sub/dir/file.txt`), а на диске лежит только
    /// имя. Скрытость считается по настоящему имени — фильтр `Ctrl+H` не должен
    /// зависеть от того, что мы дописали в подпись.
    pub fn with_display_name(
        path: PathBuf,
        display: String,
        kind: EntryKind,
        size: u64,
        modified: Option<SystemTime>,
    ) -> Self {
        let name = path
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| path.clone().into_os_string());
        let file = name.to_string_lossy();
        let hidden = file.starts_with('.') && file != "." && file != "..";
        Self {
            name,
            display,
            path,
            kind,
            size,
            modified,
            created: None,
            hidden,
        }
    }

    /// Строка `..`: путь — текущий каталог, переход вверх вычисляет панель.
    pub fn parent_row(location: &Path) -> Self {
        Self {
            name: OsString::from(".."),
            display: "..".to_string(),
            path: location.to_path_buf(),
            kind: EntryKind::Parent,
            size: 0,
            modified: None,
            created: None,
            hidden: false,
        }
    }

    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn kind(&self) -> EntryKind {
        self.kind
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    pub fn created(&self) -> Option<SystemTime> {
        self.created
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn is_dir(&self) -> bool {
        matches!(self.kind, EntryKind::Dir | EntryKind::Parent)
    }

    pub fn is_parent(&self) -> bool {
        self.kind == EntryKind::Parent
    }
}
