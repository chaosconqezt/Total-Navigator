//! Чистая модель превью: режимы, HEX-строки и границы страниц.
//!
//! Здесь нет ни файлового ввода-вывода, ни GPUI. Читает байты `fm-fs`,
//! кэширует и рисует `fm-ui`; этот модуль задаёт общий язык для всех трёх.

/// Режим показа содержимого.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMode {
    Text,
    Hex,
}

impl PreviewMode {
    pub fn is_hex(self) -> bool {
        matches!(self, Self::Hex)
    }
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
    pub fn label(&self) -> String {
        format!("{:08X}  {:<47}  |{}|", self.offset, self.hex, self.ascii)
    }
}

/// Число строк HEX-дампа для файла размером `size`.
pub fn hex_line_count(size: u64) -> usize {
    let rows = size.div_ceil(HEX_BYTES_PER_ROW as u64);
    rows.min(usize::MAX as u64) as usize
}

/// Форматирует окно байт, начиная со смещения `offset`.
///
/// `offset` должен быть кратен [`HEX_BYTES_PER_ROW`]: строки HEX-дампа
/// выравниваются по 16 байт, иначе смещения в колонке перестанут совпадать
/// с реальными позициями.
pub fn format_hex_window(offset: u64, bytes: &[u8]) -> Vec<HexRow> {
    bytes
        .chunks(HEX_BYTES_PER_ROW)
        .enumerate()
        .map(|(index, chunk)| {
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
            HexRow {
                offset: offset + (index * HEX_BYTES_PER_ROW) as u64,
                hex,
                ascii,
            }
        })
        .collect()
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
}
