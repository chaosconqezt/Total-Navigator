//! Поиск HEX-цветов в тексте для палитры редактора.
//!
//! Распознаются только самостоятельные `#RGB` и `#RRGGBB`: `#ffff` и
//! `#fffffff` — уже не цвет, а `&#123;` — HTML-сущность, а не запись цвета.
//! Одинаковые цвета в разном регистре и с трёхзначной записью объединяются
//! в одну группу, чтобы палитра не дублировала строки.

use std::ops::Range;

/// Сколько различных цветов показывать в палитре.
pub const MAX_HEX_COLORS: usize = 64;

/// Сколько вхождений вообще обходить, чтобы огромный файл не подвешивал UI.
pub const MAX_HEX_OCCURRENCES: usize = 4096;

/// Группа одинаковых цветов и их диапазоны в тексте (UTF-8 байты).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexColor {
    /// Канонический вид: `#RRGGBB` в верхнем регистре.
    pub hex: String,
    pub ranges: Vec<Range<usize>>,
}

impl HexColor {
    /// Количество вхождений цвета.
    pub fn count(&self) -> usize {
        self.ranges.len()
    }
}

/// Собирает уникальные HEX-цвета в порядке первого появления.
pub fn scan_hex_colors(text: &str) -> Vec<HexColor> {
    let bytes = text.as_bytes();
    let mut colors: Vec<HexColor> = Vec::new();
    let mut occurrences = 0usize;
    let mut index = 0usize;

    while index < bytes.len() && occurrences < MAX_HEX_OCCURRENCES {
        if bytes[index] != b'#' {
            index += 1;
            continue;
        }
        if index > 0 && matches!(bytes[index - 1], b'&' | b'#' | b'_') {
            index += 1;
            continue;
        }
        if index > 0 && bytes[index - 1].is_ascii_alphanumeric() {
            index += 1;
            continue;
        }

        let mut end = index + 1;
        while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
            end += 1;
        }
        let digits = end.saturating_sub(index + 1);
        if !matches!(digits, 3 | 6) {
            index = end.max(index + 1);
            continue;
        }
        if end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            index = end;
            continue;
        }

        let Some(hex) = canonical_hex(&text[index + 1..end]) else {
            index = end;
            continue;
        };
        let range = index..end;
        if let Some(color) = colors.iter_mut().find(|color| color.hex == hex) {
            color.ranges.push(range);
        } else if colors.len() < MAX_HEX_COLORS {
            colors.push(HexColor {
                hex,
                ranges: vec![range],
            });
        }
        occurrences += 1;
        index = end;
    }

    colors
}

/// Приводит `RGB`/`RRGGBB` к `#RRGGBB` в верхнем регистре.
pub fn canonical_hex(digits: &str) -> Option<String> {
    if !digits.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let expanded = match digits.len() {
        3 => {
            let mut value = String::with_capacity(6);
            for character in digits.chars() {
                value.push(character);
                value.push(character);
            }
            value
        }
        6 => digits.to_string(),
        _ => return None,
    };
    Some(format!("#{}", expanded.to_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_forms_share_one_group() {
        let colors = scan_hex_colors("a #fff b #FFFFFF c #123456");
        assert_eq!(colors.len(), 2);
        assert_eq!(colors[0].hex, "#FFFFFF");
        assert_eq!(colors[0].count(), 2);
        assert_eq!(colors[0].ranges, vec![2..6, 9..16]);
        assert_eq!(colors[1].hex, "#123456");
    }

    #[test]
    fn rejects_non_color_hex_like_tokens() {
        let colors = scan_hex_colors("&#123; #ffff #fffffff #abc_def #FFF0");
        assert!(colors.is_empty(), "unexpected colors: {colors:?}");
    }

    #[test]
    fn finds_colors_after_punctuation() {
        let colors = scan_hex_colors("color=#0a0B0c; border:#abc;(#def)");
        assert_eq!(colors.len(), 3);
        assert_eq!(colors[0].hex, "#0A0B0C");
        assert_eq!(colors[1].hex, "#AABBCC");
        assert_eq!(colors[2].hex, "#DDEEFF");
    }
}
