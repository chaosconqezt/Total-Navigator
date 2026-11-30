//! Постраничное чтение больших текстовых файлов.
//!
//! Файл не поднимается в память целиком. В фоне строится индекс: смещения
//! каждой N-й строки, поэтому любой странице достаточно дочитать не больше
//! `INDEX_STRIDE` строк от ближайшей контрольной точки. Пока индекс не готов,
//! `known_line_count()` возвращает `None`, а `partial_line_count()` — уже
//! проиндексированный префикс.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::ops::CancelToken;

use crate::error::FsError;
use crate::textfile::{TextEncoding, decode_file_bytes};

/// Сколько строк в одной странице превью.
pub const PREVIEW_PAGE_LINES: usize = 256;

/// Через сколько строк ставится контрольная точка индекса.
pub const INDEX_STRIDE: usize = 512;

/// Верхний предел одной строки, которую показываем. Более длинная строка
/// обрезается многоточием, но остаётся одной логической строкой.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Буфер последовательного чтения при построении индекса.
const READ_BUFFER_BYTES: usize = 256 * 1024;

/// Публикуем частичный индекс не чаще, чем раз в столько строк.
const PUBLISH_LINES: usize = 4096;

/// Прогресс построения индекса.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexProgress {
    pub lines: usize,
    pub complete: bool,
}

#[derive(Clone, Copy, Debug)]
struct Checkpoint {
    line: usize,
    offset: u64,
}

/// Индекс начала строк. Хранится в `RwLock`: воркер дописывает, читатели
/// забирают контрольные точки и читают файл независимо.
#[derive(Clone, Debug, Default)]
struct LineIndex {
    checkpoints: Vec<Checkpoint>,
    lines: usize,
    complete: bool,
}

impl LineIndex {
    fn new(size: u64) -> Self {
        if size == 0 {
            return Self {
                checkpoints: Vec::new(),
                lines: 0,
                complete: false,
            };
        }
        Self {
            checkpoints: vec![Checkpoint { line: 0, offset: 0 }],
            lines: 1,
            complete: false,
        }
    }

    fn checkpoint_for(&self, line: usize) -> Checkpoint {
        let position = self
            .checkpoints
            .partition_point(|checkpoint| checkpoint.line <= line);
        self.checkpoints[position.saturating_sub(1)]
    }
}

/// Открытый большой файл с общим индексом строк.
#[derive(Clone, Debug)]
pub struct PagedFile {
    path: PathBuf,
    size: u64,
    encoding: TextEncoding,
    index: Arc<RwLock<LineIndex>>,
}

impl PagedFile {
    pub fn new(path: impl Into<PathBuf>, size: u64, encoding: TextEncoding) -> Self {
        Self {
            path: path.into(),
            size,
            encoding,
            index: Arc::new(RwLock::new(LineIndex::new(size))),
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

    /// Точное число строк известно только после завершения индексации.
    pub fn known_line_count(&self) -> Option<usize> {
        let index = read_index(&self.index);
        index.complete.then_some(index.lines)
    }

    /// Сколько строк уже проиндексировано.
    pub fn partial_line_count(&self) -> usize {
        read_index(&self.index).lines
    }

    pub fn is_indexed(&self) -> bool {
        read_index(&self.index).complete
    }

    /// Строит индекс в фоне. Повторный вызов после завершения — no-op.
    pub fn build_index(
        &self,
        cancel: &CancelToken,
        mut report: impl FnMut(IndexProgress),
    ) -> Result<(), FsError> {
        if self.is_indexed() {
            return Ok(());
        }
        if self.size == 0 {
            let mut index = write_index(&self.index);
            index.complete = true;
            index.lines = 0;
            index.checkpoints.clear();
            drop(index);
            report(IndexProgress {
                lines: 0,
                complete: true,
            });
            return Ok(());
        }

        let file = File::open(&self.path).map_err(|error| FsError::from_io(&error, &self.path))?;
        let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, file);
        let mut line_buffer = Vec::new();
        let mut local = LineIndex::new(self.size);
        let mut offset = 0u64;
        let mut line = 0usize;
        let mut since_publish = 0usize;

        loop {
            if cancel.is_cancelled() {
                self.publish(&local);
                return Err(FsError::Canceled);
            }

            let Some(read) = read_line(&mut reader, self.encoding, &mut line_buffer, 0)
                .map_err(|error| FsError::from_io(&error, &self.path))?
            else {
                break;
            };

            let end = offset + read.consumed as u64;
            offset = end;
            line += 1;
            if read.newline && end < self.size {
                local.lines = line + 1;
                if line.is_multiple_of(INDEX_STRIDE) {
                    local.checkpoints.push(Checkpoint { line, offset: end });
                }
            } else if read.newline {
                // Последняя строка завершилась переводом строки: новой строки
                // после неё нет, `str::lines()` тоже не даёт пустого хвоста.
                local.lines = line;
            } else {
                local.lines = line;
            }

            since_publish += 1;
            if since_publish >= PUBLISH_LINES {
                since_publish = 0;
                self.publish(&local);
                report(IndexProgress {
                    lines: local.lines,
                    complete: false,
                });
            }
        }

        local.complete = true;
        if local.lines == 0 && self.size > 0 {
            local.lines = 1;
        }
        self.publish(&local);
        report(IndexProgress {
            lines: local.lines,
            complete: true,
        });
        Ok(())
    }

    fn publish(&self, local: &LineIndex) {
        let mut index = write_index(&self.index);
        index.checkpoints.clone_from(&local.checkpoints);
        index.lines = local.lines;
        index.complete = local.complete;
    }

    /// Читает строки `start..start + count`. Возвращает меньше строк, если
    /// дальше конец файла или индекс ещё не дошёл до запрошенного места.
    pub fn read_lines(&self, start: usize, count: usize) -> Result<Vec<String>, FsError> {
        if count == 0 || self.size == 0 {
            return Ok(Vec::new());
        }

        let (checkpoint, known) = {
            let index = read_index(&self.index);
            if start >= index.lines {
                return Ok(Vec::new());
            }
            (index.checkpoint_for(start), index.lines)
        };

        let skip = start - checkpoint.line;
        if skip > INDEX_STRIDE.saturating_mul(2) {
            // Индекс обещает не больше `INDEX_STRIDE` строк до контрольной
            // точки; расхождение означает повреждённый или устаревший индекс.
            return Ok(Vec::new());
        }

        let file = File::open(&self.path).map_err(|error| FsError::from_io(&error, &self.path))?;
        let mut reader = BufReader::with_capacity(READ_BUFFER_BYTES, file);
        reader
            .seek(SeekFrom::Start(checkpoint.offset))
            .map_err(|error| FsError::from_io(&error, &self.path))?;

        let mut line_buffer = Vec::new();
        for _ in 0..skip {
            if read_line(&mut reader, self.encoding, &mut line_buffer, 0)
                .map_err(|error| FsError::from_io(&error, &self.path))?
                .is_none()
            {
                return Ok(Vec::new());
            }
        }

        let mut lines = Vec::with_capacity(count.min(known.saturating_sub(start)));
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

        let mut file = File::open(&self.path).map_err(|error| FsError::from_io(&error, &self.path))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        let mut bytes = vec![0u8; len];
        file.read_exact(&mut bytes)
            .map_err(|error| FsError::from_io(&error, &self.path))?;
        Ok(bytes)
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

fn read_index(index: &RwLock<LineIndex>) -> RwLockReadGuard<'_, LineIndex> {
    index.read().unwrap_or_else(PoisonError::into_inner)
}

fn write_index(index: &RwLock<LineIndex>) -> RwLockWriteGuard<'_, LineIndex> {
    index.write().unwrap_or_else(PoisonError::into_inner)
}
