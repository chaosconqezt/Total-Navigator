//! Лёгкий построчный разбор Markdown для просмотрщика.
//!
//! Это не CommonMark: поддерживается ровно то, что встречается в README,
//! заметках и документации — заголовки, списки, цитаты, блоки кода,
//! горизонтальные линии и базовый инлайн (`**`, `*`, `` ` ``, ссылки).
//! Таблицы, HTML и вложенные блоки намеренно не разбираются: их место —
//! отдельные пункты roadmap. Разбор не знает про UI и не меняет текст.

/// Строка после разбора.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownLine {
    pub kind: MarkdownKind,
    /// Уровень вложенности списков и цитат: 0 — верхний.
    pub indent: u8,
    pub spans: Vec<MarkdownSpan>,
}

/// Блочный тип строки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownKind {
    Text,
    Heading(u8),
    Bullet,
    /// Маркер нумерованного списка вместе с точкой или скобкой: `1.`, `2)`.
    Ordered(String),
    Quote,
    Code,
    Rule,
    Blank,
}

/// Инлайн-фрагмент строки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownSpan {
    Text(String),
    Strong(String),
    Emphasis(String),
    Code(String),
    Link(String),
}

/// Разбирает строки файла. Длина результата всегда равна длине входа,
/// чтобы номер строки в просмотрщике совпадал с файлом.
pub fn parse(lines: &[String]) -> Vec<MarkdownLine> {
    let mut parsed = Vec::with_capacity(lines.len());
    let mut fence = None;

    for raw in lines {
        let trimmed = raw.trim_start();
        if let Some(marker) = fence {
            if is_fence(trimmed, marker) {
                fence = None;
                parsed.push(code_marker());
            } else {
                parsed.push(code_line(raw));
            }
            continue;
        }
        if let Some(marker) = fence_marker(trimmed) {
            fence = Some(marker);
            parsed.push(code_marker());
            continue;
        }
        parsed.push(parse_line(raw));
    }

    parsed
}

fn parse_line(raw: &str) -> MarkdownLine {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() {
        return MarkdownLine {
            kind: MarkdownKind::Blank,
            indent: 0,
            spans: Vec::new(),
        };
    }

    if let Some((level, text)) = heading(trimmed) {
        return MarkdownLine {
            kind: MarkdownKind::Heading(level),
            indent: 0,
            spans: inline(text),
        };
    }

    if is_rule(trimmed) {
        return MarkdownLine {
            kind: MarkdownKind::Rule,
            indent: 0,
            spans: Vec::new(),
        };
    }

    if let Some(quote) = trimmed.strip_prefix('>') {
        let quote = quote.strip_prefix(' ').unwrap_or(quote);
        return MarkdownLine {
            kind: MarkdownKind::Quote,
            indent: indent_level(raw),
            spans: inline(quote),
        };
    }

    if let Some(item) = bullet(trimmed) {
        return MarkdownLine {
            kind: MarkdownKind::Bullet,
            indent: indent_level(raw),
            spans: inline(item),
        };
    }

    if let Some((marker, item)) = ordered(trimmed) {
        return MarkdownLine {
            kind: MarkdownKind::Ordered(marker),
            indent: indent_level(raw),
            spans: inline(item),
        };
    }

    MarkdownLine {
        kind: MarkdownKind::Text,
        indent: 0,
        spans: inline(trimmed),
    }
}

fn heading(text: &str) -> Option<(u8, &str)> {
    let hashes = text
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &text[hashes..];
    match rest.strip_prefix(' ') {
        Some(rest) => Some((hashes as u8, rest)),
        None if rest.is_empty() => Some((hashes as u8, "")),
        None => None,
    }
}

fn is_rule(text: &str) -> bool {
    let mut characters = text.chars().filter(|character| !character.is_whitespace());
    let Some(first) = characters.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1;
    for character in characters {
        if character != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn bullet(text: &str) -> Option<&str> {
    for marker in ['-', '*', '+'] {
        if let Some(rest) = text.strip_prefix(marker) {
            if rest.is_empty() {
                return Some("");
            }
            if let Some(rest) = rest.strip_prefix(' ') {
                return Some(rest);
            }
        }
    }
    None
}

fn ordered(text: &str) -> Option<(String, &str)> {
    let digits = text
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let rest = &text[digits..];
    let (separator, rest) = match rest.chars().next() {
        Some(separator @ ('.' | ')')) => (separator, &rest[1..]),
        _ => return None,
    };
    let rest = rest.strip_prefix(' ')?;
    Some((format!("{}{separator}", &text[..digits]), rest))
}

fn indent_level(raw: &str) -> u8 {
    let mut width = 0usize;
    for character in raw.chars() {
        match character {
            ' ' => width += 1,
            '\t' => width += 4,
            _ => break,
        }
    }
    ((width / 2).min(3)) as u8
}

fn fence_marker(text: &str) -> Option<char> {
    if text.starts_with("```") {
        Some('`')
    } else if text.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn is_fence(text: &str, marker: char) -> bool {
    text.chars()
        .take_while(|character| *character == marker)
        .count()
        >= 3
}

fn code_marker() -> MarkdownLine {
    MarkdownLine {
        kind: MarkdownKind::Code,
        indent: 0,
        spans: Vec::new(),
    }
}

fn code_line(raw: &str) -> MarkdownLine {
    MarkdownLine {
        kind: MarkdownKind::Code,
        indent: 0,
        spans: vec![MarkdownSpan::Text(raw.to_string())],
    }
}

fn inline(text: &str) -> Vec<MarkdownSpan> {
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let mut rest = text;

    while !rest.is_empty() {
        if let Some((span, consumed)) = next_span(rest) {
            push_text(&mut buffer, &mut spans);
            spans.push(span);
            rest = &rest[consumed..];
        } else if let Some(character) = rest.chars().next() {
            buffer.push(character);
            rest = &rest[character.len_utf8()..];
        } else {
            break;
        }
    }

    push_text(&mut buffer, &mut spans);
    spans
}

fn push_text(buffer: &mut String, spans: &mut Vec<MarkdownSpan>) {
    if buffer.is_empty() {
        return;
    }
    spans.push(MarkdownSpan::Text(std::mem::take(buffer)));
}

fn next_span(text: &str) -> Option<(MarkdownSpan, usize)> {
    if let Some(rest) = text.strip_prefix('`')
        && let Some(end) = rest.find('`')
        && end > 0
    {
        return Some((MarkdownSpan::Code(rest[..end].to_string()), end + 2));
    }

    for marker in ["**", "__"] {
        if let Some(rest) = text.strip_prefix(marker)
            && let Some(end) = rest.find(marker)
            && end > 0
        {
            return Some((
                MarkdownSpan::Strong(rest[..end].to_string()),
                marker.len() + end + marker.len(),
            ));
        }
    }

    for marker in ['*', '_'] {
        if let Some(rest) = text.strip_prefix(marker)
            && let Some(end) = rest.find(marker)
            && end > 0
        {
            let inner = &rest[..end];
            if !inner.starts_with(' ') && !inner.ends_with(' ') {
                return Some((MarkdownSpan::Emphasis(inner.to_string()), end + 2));
            }
        }
    }

    if let Some(rest) = text.strip_prefix('[')
        && let Some(close) = rest.find("](")
        && close > 0
    {
        let after = &rest[close + 2..];
        if let Some(end) = after.find(')') {
            let label = &rest[..close];
            return Some((
                MarkdownSpan::Link(label.to_string()),
                1 + close + 2 + end + 1,
            ));
        }
    }

    None
}

/// Тон строки для просмотрщика: разметка решает, как строка выглядит в `F3`.
///
/// Тон отдаётся только там, где он что-то значит: обычный текст, пункты
/// списков и пустые строки остаются `Plain` — иначе подсветкой становится всё.
pub fn line_class(kind: &MarkdownKind) -> crate::highlight::LineClass {
    use crate::highlight::LineClass;
    match kind {
        MarkdownKind::Heading(level) => LineClass::Heading(*level),
        MarkdownKind::Quote => LineClass::Quote,
        MarkdownKind::Code => LineClass::Code,
        MarkdownKind::Rule => LineClass::Rule,
        MarkdownKind::Text
        | MarkdownKind::Bullet
        | MarkdownKind::Ordered(_)
        | MarkdownKind::Blank => LineClass::Plain,
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkdownKind, MarkdownSpan, line_class, parse};

    #[test]
    fn markup_lines_get_a_tone_and_plain_ones_do_not() {
        use crate::highlight::LineClass;
        assert_eq!(line_class(&MarkdownKind::Heading(2)), LineClass::Heading(2));
        assert_eq!(line_class(&MarkdownKind::Quote), LineClass::Quote);
        assert_eq!(line_class(&MarkdownKind::Code), LineClass::Code);
        assert_eq!(line_class(&MarkdownKind::Rule), LineClass::Rule);
        for kind in [
            MarkdownKind::Text,
            MarkdownKind::Bullet,
            MarkdownKind::Ordered(String::from("1.")),
            MarkdownKind::Blank,
        ] {
            assert_eq!(line_class(&kind), LineClass::Plain, "{kind:?}");
        }
    }

    #[test]
    fn parses_headings_lists_quotes_and_rules() {
        let lines: Vec<String> = [
            "# Title",
            "- first",
            "  1. nested",
            "> quoted",
            "---",
            "plain **bold** and `code`",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        let parsed = parse(&lines);

        assert_eq!(parsed[0].kind, MarkdownKind::Heading(1));
        assert_eq!(parsed[1].kind, MarkdownKind::Bullet);
        assert_eq!(parsed[2].kind, MarkdownKind::Ordered("1.".to_string()));
        assert_eq!(parsed[2].indent, 1);
        assert_eq!(parsed[3].kind, MarkdownKind::Quote);
        assert_eq!(parsed[4].kind, MarkdownKind::Rule);
        assert_eq!(
            parsed[5].spans,
            vec![
                MarkdownSpan::Text("plain ".to_string()),
                MarkdownSpan::Strong("bold".to_string()),
                MarkdownSpan::Text(" and ".to_string()),
                MarkdownSpan::Code("code".to_string()),
            ]
        );
    }

    #[test]
    fn fenced_code_is_not_parsed_as_markdown() {
        let lines: Vec<String> = ["```", "# not a heading", "- not a list", "```"]
            .into_iter()
            .map(str::to_string)
            .collect();

        let parsed = parse(&lines);

        assert_eq!(parsed[0].kind, MarkdownKind::Code);
        assert_eq!(parsed[1].kind, MarkdownKind::Code);
        assert_eq!(parsed[2].kind, MarkdownKind::Code);
        assert_eq!(parsed[3].kind, MarkdownKind::Code);
    }

    #[test]
    fn parses_inline_links_and_keeps_unmatched_markers() {
        let parsed = parse(&[String::from("[docs](./README.md) **open")]);

        assert_eq!(
            parsed[0].spans,
            vec![
                MarkdownSpan::Link("docs".to_string()),
                MarkdownSpan::Text(" **open".to_string()),
            ]
        );
    }
}
