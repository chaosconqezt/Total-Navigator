//! Чистая модель превью: режимы, HEX-строки и границы страниц.
//! Ни файлового ввода-вывода, ни GPUI: байты читает `tn-fs`, рисует `tn-ui`, а этот модуль
//! задаёт общий язык для всех трёх.

/// Режим показа содержимого.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMode {
    Text,
    Hex,
}


/// Сколько байт в одной строке HEX-режима.
pub const HEX_BYTES_PER_ROW: usize = 16;

/// Одна строка HEX-дампа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexRow {
    /// Смещение первого байта строки в файле.
    pub offset: u64,
    /// Байты в шестнадцатеричном виде, по 16 на строку.
    pub hex: String,
    /// Печатаемое представление тех же байт.
    pub ascii: String,
}

impl HexRow {
    /// Одна строка дампа по куску байтов (не длиннее строки): `offset` — начало куска.
    /// Построчному чтению не нужен Vec на строку ради единственной строки.
    pub fn from_chunk(offset: u64, chunk: &[u8]) -> Self {
        let mut hex = String::with_capacity(HEX_BYTES_PER_ROW * 3);
        let mut ascii = String::with_capacity(HEX_BYTES_PER_ROW);
        for (byte_index, byte) in chunk.iter().enumerate() {
            if byte_index > 0 {
                hex.push(' ');
            }
            hex.push_str(&format!("{byte:02X}"));
            ascii.push(if (0x20..=0x7E).contains(byte) {
                char::from(*byte)
            } else {
                '.'
            });
        }
        Self {
            offset,
            hex,
            ascii,
        }
    }

    pub fn label(&self) -> String {
        format!("{:08X}  {:<47}  |{}|", self.offset, self.hex, self.ascii)
    }
}

/// Число строк HEX-дампа для файла размером `size`.
pub fn hex_line_count(size: u64) -> usize {
    hex_line_count_with(size, HEX_BYTES_PER_ROW)
}

/// То же для строки дампа другой длины («двоичный» вид Lister — 64 знака). Нулевая ширина
/// считается как [`HEX_BYTES_PER_ROW`]: делить на ноль здесь нечему, а пустой файл — ноль строк.
pub fn hex_line_count_with(size: u64, per_row: usize) -> usize {
    let per_row = (per_row.max(1)) as u64;
    let rows = size.div_ceil(per_row);
    rows.min(usize::MAX as u64) as usize
}

/// Форматирует окно байт, начиная со смещения `offset`.
/// `offset` должен быть кратен [`HEX_BYTES_PER_ROW`]: строки HEX-дампа выравниваются по 16 байт,
/// иначе смещения в колонке перестанут совпадать с реальными позициями.
pub fn format_hex_window(offset: u64, bytes: &[u8]) -> Vec<HexRow> {
    bytes
        .chunks(HEX_BYTES_PER_ROW)
        .enumerate()
        .map(|(index, chunk)| {
            HexRow::from_chunk(offset + (index * HEX_BYTES_PER_ROW) as u64, chunk)
        })
        .collect()
}

// кэш превью
// Зачем: `F3` на том же файле не должен ни читать его снова, ни разбирать разметку второй раз.
// Ключ отвечает «тот же ли это файл», счётчики — «взяли готовое или пересчитали». Здесь только
// модель: значение хранит вызывающий, файлов и `Arc` в `tn-core` нет.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Чем один показ файла отличается от другого.
/// Путь — переименование делает старые байты чужими; длина и время изменения — правка снаружи
/// меняет файл, не меняя путь. Для превью метки достаточно: худшее при промахе — лишнее чтение
/// (редактор, где ошибка дороже, сверяет ещё и свёртку содержимого).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewKey {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
}

impl PreviewKey {
    pub fn new(path: impl Into<PathBuf>, size: u64, modified: Option<SystemTime>) -> Self {
        Self {
            path: path.into(),
            size,
            modified,
        }
    }

    /// Ключ по пути и метке файла — то, что вернул `tn_fs::file_stamp`.
    #[allow(clippy::self_named_constructors)]
    pub fn of(path: &Path, size: u64, modified: Option<SystemTime>) -> Self {
        Self::new(path, size, modified)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn modified(&self) -> Option<SystemTime> {
        self.modified
    }
}

/// Что видно про кэш: попадания, промахи и занятость.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
}

impl PreviewStats {
    /// Сколько раз спрашивали — сумма попаданий и промахов.
    pub fn total(&self) -> u64 {
        self.hits + self.misses
    }
}

/// Кэш превью на один файл: в просмотре одновременно открыт ровно один. Слот один намеренно:
/// вторая запись обещала бы «кэш многих файлов», которого никто не проверяет. Значение отдаётся
/// копией — владение остаётся у просмотра, а кэш не держит ссылок на живое состояние.
#[derive(Debug)]
pub struct PreviewCache<V> {
    slot: Option<(PreviewKey, V)>,
    hits: u64,
    misses: u64,
}

impl<V> Default for PreviewCache<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> PreviewCache<V> {
    pub fn new() -> Self {
        Self {
            slot: None,
            hits: 0,
            misses: 0,
        }
    }

    /// Положить значение по ключу: прежний слот заменяется.
    pub fn put(&mut self, key: PreviewKey, value: V) {
        self.slot = Some((key, value));
    }

    /// Забыть содержимое, не трогая счётчики: файл изменили снаружи.
    pub fn forget(&mut self) {
        self.slot = None;
    }

    pub fn stats(&self) -> PreviewStats {
        PreviewStats {
            hits: self.hits,
            misses: self.misses,
            entries: usize::from(self.slot.is_some()),
        }
    }
}

/// Попадание отдаёт копию, поэтому `get` требует `Clone`; всё остальное — нет.
impl<V: Clone> PreviewCache<V> {
    /// Взять готовое по ключу.
    /// Счётчики двигаются здесь, а не в `put`: вопрос «пересчитывали или взяли» задаётся в момент
    /// показа. Промах заодно освобождает слот — байты другого файла держать незачем.
    pub fn get(&mut self, key: &PreviewKey) -> Option<V> {
        match self.slot.as_ref() {
            Some((cached, value)) if cached == key => {
                self.hits += 1;
                Some(value.clone())
            }
            _ => {
                self.misses += 1;
                self.slot = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_window_keeps_offsets_and_ascii() {
        let bytes = b"Hello, world!\0\x01";
        let rows = format_hex_window(0x20, bytes);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].offset, 0x20);
        assert_eq!(rows[0].hex, "48 65 6C 6C 6F 2C 20 77 6F 72 6C 64 21 00 01");
        assert_eq!(rows[0].ascii, "Hello, world!..");
    }

    #[test]
    fn hex_rows_advance_by_sixteen_bytes() {
        let bytes = vec![0u8; 40];
        let rows = format_hex_window(0x100, &bytes);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].offset, 0x100);
        assert_eq!(rows[1].offset, 0x110);
        assert_eq!(rows[2].offset, 0x120);
        assert_eq!(rows[2].hex.split(' ').count(), 8);
    }

    #[test]
    fn hex_line_count_matches_rows() {
        assert_eq!(hex_line_count(0), 0);
        assert_eq!(hex_line_count(1), 1);
        assert_eq!(hex_line_count(16), 1);
        assert_eq!(hex_line_count(17), 2);
    }

    fn key(path: &str, size: u64, secs: u64) -> PreviewKey {
        PreviewKey::new(path, size, Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)))
    }

    #[test]
    fn a_second_look_at_the_same_file_is_a_hit() {
        let mut cache: PreviewCache<&str> = PreviewCache::new();
        assert_eq!(cache.get(&key("/tmp/a.txt", 10, 1)), None, "первый раз — читать");
        assert_eq!(cache.stats().misses, 1);
        cache.put(key("/tmp/a.txt", 10, 1), "байты");
        assert_eq!(cache.get(&key("/tmp/a.txt", 10, 1)), Some("байты"));
        assert_eq!(
            cache.stats(),
            PreviewStats {
                hits: 1,
                misses: 1,
                entries: 1
            }
        );
        assert_eq!(cache.stats().total(), 2);
    }

    #[test]
    fn a_file_changed_on_disk_is_a_miss_not_stale_bytes() {
        let mut cache: PreviewCache<&str> = PreviewCache::new();
        cache.put(key("/tmp/a.txt", 10, 1), "старое");
        assert_eq!(cache.get(&key("/tmp/a.txt", 11, 1)), None, "длина другая");
        cache.put(key("/tmp/a.txt", 11, 1), "новое");
        assert_eq!(
            cache.get(&key("/tmp/a.txt", 11, 1)),
            Some("новое"),
            "та же метка — то же содержимое"
        );
        assert_eq!(cache.get(&key("/tmp/a.txt", 11, 2)), None, "время другое");
    }

    #[test]
    fn a_renamed_file_is_a_miss_because_the_path_is_in_the_key() {
        let mut cache: PreviewCache<&str> = PreviewCache::new();
        cache.put(key("/tmp/a.txt", 10, 1), "те же байты");
        assert_eq!(cache.get(&key("/tmp/b.txt", 10, 1)), None);
        assert_eq!(cache.stats().entries, 0, "чужой ключ освобождает слот");
    }

    #[test]
    fn a_miss_keeps_the_counters_and_forget_keeps_them_too() {
        let mut cache: PreviewCache<&str> = PreviewCache::new();
        cache.put(key("/tmp/a.txt", 10, 1), "байты");
        cache.forget();
        assert_eq!(cache.stats().entries, 0);
        assert_eq!(cache.get(&key("/tmp/a.txt", 10, 1)), None);
        assert_eq!(cache.stats().hits, 0, "forget — не промах");
        assert_eq!(cache.stats().misses, 1);
    }

    #[test]
    fn the_key_answers_what_it_was_built_from() {
        let key = key("/tmp/a.txt", 42, 7);
        assert_eq!(key.path(), Path::new("/tmp/a.txt"));
        assert_eq!(key.size(), 42);
        assert_eq!(key.modified(), Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(7)));
        assert_eq!(PreviewKey::of(Path::new("/tmp/a.txt"), 42, None).modified(), None);
    }
}
