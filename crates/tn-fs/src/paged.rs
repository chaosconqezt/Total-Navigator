//! Постраничное чтение больших текстовых файлов.
//!
//! Файл не поднимается в память целиком: страница читается от начала файла до нужной строки и
//! дальше не идёт. **Индекса строк здесь больше нет** (`FM-55`, №11): он был публичным обещанием
//! без единого вызывающего и без отмены внутри длинной строки. Вернётся вместе с тем, кому он нужен,
//! и сразу с отменой; до тех пор `PagedFile` обещает только то, что делает.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::error::FsError;
use crate::textfile::{TextEncoding, decode_file_bytes};

/// Сколько строк в одной странице превью.
pub const PREVIEW_PAGE_LINES: usize = 256;

/// Верхний предел одной строки, которую показываем. Более длинная строка
/// обрезается многоточием, но остаётся одной логической строкой.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Буфер последовательного чтения страницы.
const READ_BUFFER_BYTES: usize = 256 * 1024;

/// Открытый большой файл: путь, размер и кодировка. Строки читаются с начала файла.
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

    /// Читает строки `start..start + count`. Возвращает меньше строк, если
    /// дальше конец файла или индекс ещё не дошёл до запрошенного места.
    pub fn read_lines(&self, start: usize, count: usize) -> Result<Vec<String>, FsError> {
        if count == 0 || self.size == 0 {
            return Ok(Vec::new());
        }

        let file = crate::ops::open_regular_for_copy(&self.path)?;
        let before = self.read_snapshot(&file)?;
        let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, file);

        // Пропуск строк идёт от начала файла: индекса контрольных точек нет, и это названо в
        // описании модуля. Для страницы это ровно `start` прочитанных строк, не больше.
        let mut line_buffer = Vec::new();
        for _ in 0..start {
            if read_line(&mut reader, self.encoding, &mut line_buffer, 0)
                .map_err(|error| FsError::from_io(&error, &self.path))?
                .is_none()
            {
                self.check_read_snapshot(reader.get_ref(), &before)?;
                return Ok(Vec::new());
            }
        }

        let mut lines = Vec::with_capacity(count);
        for _ in 0..count {
            let Some(read) =
                read_line(&mut reader, self.encoding, &mut line_buffer, MAX_LINE_BYTES)
                    .map_err(|error| FsError::from_io(&error, &self.path))?
            else {
                break;
            };

            let newline_len = if read.newline {
                newline_len(self.encoding)
            } else {
                0
            };
            let content_len = read.consumed.saturating_sub(newline_len);
            let truncated = content_len > line_buffer.len();
            let mut text = decode_line(&line_buffer, self.encoding);
            if truncated {
                text.push('…');
            }
            lines.push(text);
        }
        self.check_read_snapshot(reader.get_ref(), &before)?;
        Ok(lines)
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

#[derive(Clone, Copy, Debug)]
struct LineRead {
    consumed: usize,
    newline: bool,
}

/// Читает одну строку, включая перевод строки в `consumed`, но не в `buf`
/// сверх `cap`. `cap == 0` означает «прочитать и выбросить»: так индекс
/// пропускает строки, не собирая их содержимое.
fn read_line<R: BufRead>(
    reader: &mut R,
    encoding: TextEncoding,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Option<LineRead>> {
    buf.clear();

    if encoding.is_utf16() {
        return read_utf16_line(reader, encoding, buf, cap);
    }

    let mut consumed = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((consumed > 0).then_some(LineRead {
                consumed,
                newline: false,
            }));
        }

        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            let take = position + 1;
            append_capped(buf, &available[..take], cap);
            reader.consume(take);
            consumed += take;
            return Ok(Some(LineRead {
                consumed,
                newline: true,
            }));
        }

        let take = available.len();
        append_capped(buf, available, cap);
        reader.consume(take);
        consumed += take;
    }
}

fn read_utf16_line<R: BufRead>(
    reader: &mut R,
    encoding: TextEncoding,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Option<LineRead>> {
    let mut consumed = 0usize;
    let mut pair = [0u8; 2];
    loop {
        match reader.read_exact(&mut pair) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok((consumed > 0).then_some(LineRead {
                    consumed,
                    newline: false,
                }));
            }
            Err(error) => return Err(error),
        }

        consumed += 2;
        let unit = if encoding == TextEncoding::Utf16Le {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        };
        if unit == 0x000A {
            append_capped(buf, &pair, cap);
            return Ok(Some(LineRead {
                consumed,
                newline: true,
            }));
        }
        append_capped(buf, &pair, cap);
    }
}

fn append_capped(buf: &mut Vec<u8>, bytes: &[u8], cap: usize) {
    let free = cap.saturating_sub(buf.len());
    if free == 0 {
        return;
    }
    let take = bytes.len().min(free);
    buf.extend_from_slice(&bytes[..take]);
}

fn newline_len(encoding: TextEncoding) -> usize {
    if encoding.is_utf16() { 2 } else { 1 }
}

fn decode_line(bytes: &[u8], encoding: TextEncoding) -> String {
    decode_file_bytes(strip_newline(bytes, encoding), encoding)
}

fn strip_newline(bytes: &[u8], encoding: TextEncoding) -> &[u8] {
    match encoding {
        TextEncoding::Utf16Le => match bytes.strip_suffix(&[0x0A, 0x00]) {
            Some(line) => line.strip_suffix(&[0x0D, 0x00]).unwrap_or(line),
            None => bytes,
        },
        TextEncoding::Utf16Be => match bytes.strip_suffix(&[0x00, 0x0A]) {
            Some(line) => line.strip_suffix(&[0x00, 0x0D]).unwrap_or(line),
            None => bytes,
        },
        _ => match bytes.strip_suffix(b"\n") {
            Some(line) => line.strip_suffix(b"\r").unwrap_or(line),
            None => bytes,
        },
    }
}
