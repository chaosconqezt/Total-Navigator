//! Диапазоны байт открытого файла для HEX/бинарного просмотра (`F3`).
//!
//! Файл не поднимается в память целиком: читается только показанный диапазон, а снимок
//! при открытии сверяется после чтения — подмена по тому же пути не отдаёт чужие байты.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::textfile::TextEncoding;

/// Открытый файл просмотра: путь, размер и кодировка; читаются диапазоны байт.
#[derive(Clone, Debug)]
pub struct PagedFile {
    path: PathBuf,
    size: u64,
    encoding: TextEncoding,
    /// Идентичность файла при создании страницы: замена по тому же пути не должна подменить F3.
    expected: Option<crate::ops::Snapshot>,
}

impl PagedFile {
    pub fn new(path: impl Into<PathBuf>, size: u64, encoding: TextEncoding) -> Self {
        let path = path.into();
        let expected = crate::ops::snapshot(&path).ok();
        Self {
            path,
            size,
            encoding,
            expected,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    /// Читает диапазон байт для HEX-режима.
    pub fn read_bytes(&self, offset: u64, len: usize) -> Result<Vec<u8>, FsError> {
        let offset = offset.min(self.size);
        let available = self.size - offset;
        let len = len.min(available.min(usize::MAX as u64) as usize);
        if len == 0 {
            return Ok(Vec::new());
        }

        let mut file = crate::ops::open_regular_for_copy(&self.path)?;
        let before = self.read_snapshot(&file)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        let mut bytes = vec![0u8; len];
        file.read_exact(&mut bytes)
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        self.check_read_snapshot(&file, &before)?;
        Ok(bytes)
    }

    fn read_snapshot(&self, file: &std::fs::File) -> Result<crate::ops::Snapshot, FsError> {
        let meta = file
            .metadata()
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        let shot = crate::ops::snapshot_from_metadata(&self.path, &meta);
        if meta.len() != self.size
            || !self.path_matches(&shot)
            || self
                .expected
                .as_ref()
                .is_some_and(|expected| !expected.same_element(&shot))
        {
            return Err(FsError::ElementChanged {
                path: self.path.clone(),
            });
        }
        Ok(shot)
    }

    fn path_matches(&self, shot: &crate::ops::Snapshot) -> bool {
        std::fs::metadata(&self.path).ok().is_some_and(|meta| {
            shot.same_element(&crate::ops::snapshot_from_metadata(&self.path, &meta))
        })
    }

    fn check_read_snapshot(
        &self,
        file: &std::fs::File,
        before: &crate::ops::Snapshot,
    ) -> Result<(), FsError> {
        let after = file
            .metadata()
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        if !before.same_element(&crate::ops::snapshot_from_metadata(&self.path, &after))
            || !self.path_matches(before)
        {
            return Err(FsError::ElementChanged {
                path: self.path.clone(),
            });
        }
        Ok(())
    }
}
