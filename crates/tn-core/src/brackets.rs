//! Подсветка парной скобки и переход к ней без парсеров.
//!
//! Поиск линейный: скобка под курсором (или перед ним) раскрывается счётчиком
//! вложенности. Строки и комментарии не разбираются — это намеренно дешёвая
//! подсветка, а не синтаксический анализ.

use std::ops::Range;

/// Обе скобки пары в байтовых смещениях UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BracketMatch {
    /// Открывающая скобка.
    pub open: Range<usize>,
    /// Закрывающая скобка.
    pub close: Range<usize>,
}

/// Находит пару для скобки под курсором или сразу перед ним.
///
/// Курсор в UTF-8 смещении; пустое значение означает, что рядом нет скобки
/// или пара не найдена.
pub fn find_match(text: &str, caret: usize) -> Option<BracketMatch> {
    if caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let offset = bracket_offset(text, caret)?;
    let byte = text.as_bytes()[offset];
    let (open_byte, close_byte, forward) = pair_for(byte)?;

    if forward {
        let mut depth = 1usize;
        for (index, current) in text[offset + 1..].bytes().enumerate() {
            let index = offset + 1 + index;
            if current == open_byte {
                depth += 1;
            } else if current == close_byte {
                depth -= 1;
                if depth == 0 {
                    return Some(BracketMatch {
                        open: offset..offset + 1,
                        close: index..index + 1,
                    });
                }
            }
        }
        None
    } else {
        let mut depth = 1usize;
        for (index, current) in text[..offset].bytes().enumerate().rev() {
            if current == close_byte {
                depth += 1;
            } else if current == open_byte {
                depth -= 1;
                if depth == 0 {
                    return Some(BracketMatch {
                        open: index..index + 1,
                        close: offset..offset + 1,
                    });
                }
            }
        }
        None
    }
}

/// Скобка под курсором имеет приоритет; иначе смотрим символ перед ним.
fn bracket_offset(text: &str, caret: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if caret < bytes.len() && is_bracket(bytes[caret]) {
        return Some(caret);
    }
    if caret > 0 && is_bracket(bytes[caret - 1]) {
        return Some(caret - 1);
    }
    None
}

fn is_bracket(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

/// Пара и направление поиска для байта скобки.
fn pair_for(byte: u8) -> Option<(u8, u8, bool)> {
    match byte {
        b'(' => Some((b'(', b')', true)),
        b'[' => Some((b'[', b']', true)),
        b'{' => Some((b'{', b'}', true)),
        b')' => Some((b'(', b')', false)),
        b']' => Some((b'[', b']', false)),
        b'}' => Some((b'{', b'}', false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_nested_brackets() {
        let text = "call(inner[1], { value: (2) })";
        let caret = text.find('(').expect("opening bracket");
        let found = find_match(text, caret).expect("matching close");
        assert_eq!(&text[found.open], "(");
        assert_eq!(&text[found.close.clone()], ")");
        assert_eq!(found.close.start, text.len() - 1);
    }

    #[test]
    fn matches_backwards_from_a_closing_bracket() {
        let text = "{ one: [1, 2] }";
        let caret = text.find(']').expect("closing bracket");
        let found = find_match(text, caret).expect("matching open");
        assert_eq!(&text[found.open], "[");
    }

    #[test]
    fn prefers_the_bracket_under_the_caret() {
        let text = "()[]";
        let found = find_match(text, 0).expect("first pair");
        assert_eq!(found.close.start, 1);
        let found = find_match(text, 2).expect("second pair");
        assert_eq!(found.close.start, 3);
    }

    #[test]
    fn reports_no_pair_for_unbalanced_or_plain_text() {
        assert!(find_match("(open", 0).is_none());
        assert!(find_match("plain", 3).is_none());
    }
}
