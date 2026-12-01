//! Лёгкий построчный разбор Markdown для просмотрщика.
//!
//! Это не CommonMark: поддерживается ровно то, что встречается в README,
//! заметках и документации — заголовки, списки, цитаты, блоки кода,
//! горизонтальные линии, таблицы и базовый инлайн (`**`, `*`, `` ` ``, ссылки).
//! HTML и вложенные блоки намеренно не разбираются: их место —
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
    /// Строка таблицы: ячейки уже без разметки, ширины общие на всю таблицу.
    TableRow {
        cells: Vec<String>,
        widths: Vec<usize>,
        header: bool,
    },
    /// Линия под шапкой таблицы.
    TableRule { widths: Vec<usize> },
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
    let mut index = 0;

    while index < lines.len() {
        let raw = &lines[index];
        let trimmed = raw.trim_start();
        if let Some(marker) = fence {
            if is_fence(trimmed, marker) {
                fence = None;
                parsed.push(code_marker());
            } else {
                parsed.push(code_line(raw));
            }
            index += 1;
            continue;
        }
        if let Some(marker) = fence_marker(trimmed) {
            fence = Some(marker);
            parsed.push(code_marker());
            index += 1;
            continue;
        }
        // Таблица — блок, а не строка: ширины колонок общие, иначе столбцы
        // «пляшут» от строки к строке.
        if let Some(end) = table_end(lines, index) {
            push_table(&lines[index..end], &mut parsed);
            index = end;
            continue;
        }
        parsed.push(parse_line(raw));
        index += 1;
    }

    parsed
}

/// Конец таблицы (не включая): шапка, линия под ней и строки с тем же числом
/// колонок. `None` — обычный текст, даже если в строке есть `|`.
fn table_end(lines: &[String], start: usize) -> Option<usize> {
    let header = table_cells(lines.get(start)?)?;
    let separator = lines.get(start + 1)?;
    if !is_table_separator(separator) {
        return None;
    }
    if table_cells(separator)?.len() != header.len() {
        return None;
    }
    let mut end = start + 2;
    while let Some(line) = lines.get(end) {
        if is_table_separator(line) {
            break;
        }
        let Some(cells) = table_cells(line) else {
            break;
        };
        if cells.len() != header.len() {
            break;
        }
        end += 1;
    }
    Some(end)
}

/// Складывает блок таблицы в те же по длине строки: шапка, линия, тело.
fn push_table(block: &[String], parsed: &mut Vec<MarkdownLine>) {
    let Some(header) = block.first().and_then(|line| table_cells(line)) else {
        return;
    };
    let mut rows: Vec<Vec<String>> = vec![header.iter().map(|cell| plain_inline(cell)).collect()];
    for line in block.iter().skip(2) {
        if let Some(cells) = table_cells(line) {
            rows.push(cells.iter().map(|cell| plain_inline(cell)).collect());
        }
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let table_rule = MarkdownLine {
        kind: MarkdownKind::TableRule {
            widths: widths.clone(),
        },
        indent: 0,
        spans: Vec::new(),
    };
    for (index, row) in rows.into_iter().enumerate() {
        parsed.push(MarkdownLine {
            kind: MarkdownKind::TableRow {
                cells: row,
                widths: widths.clone(),
                header: index == 0,
            },
            indent: 0,
            spans: Vec::new(),
        });
        if index == 0 {
            parsed.push(table_rule.clone());
        }
    }
}

/// Ячейки строки таблицы: без крайних `|`, с обрезанными пробелами.
fn table_cells(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let cells: Vec<String> = inner.split('|').map(|cell| cell.trim().to_string()).collect();
    if cells.is_empty() {
        None
    } else {
        Some(cells)
    }
}

/// Линия `| --- | :---: |`: только дефисы и двоеточия, хотя бы один дефис.
fn is_table_separator(line: &str) -> bool {
    let Some(cells) = table_cells(line) else {
        return false;
    };
    cells.iter().all(|cell| {
        !cell.is_empty()
            && cell.chars().all(|character| matches!(character, '-' | ':'))
            && cell.contains('-')
    })
}

/// Текст ячейки без маркеров: таблица выравнивается по видимым буквам.
fn plain_inline(text: &str) -> String {
    inline(text)
        .into_iter()
        .map(|span| match span {
            MarkdownSpan::Text(text)
            | MarkdownSpan::Strong(text)
            | MarkdownSpan::Emphasis(text)
            | MarkdownSpan::Code(text)
            | MarkdownSpan::Link(text) => text,
        })
        .collect()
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

/// Начертание куска строки при показе разметки.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStyle {
    Text,
    Strong,
    Emphasis,
    Code,
    Link,
}

/// Кусок строки: текст уже без маркеров, вьюха только раскрашивает.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: RunStyle,
}

/// Строка, готовая к показу: `runs` склеиваются в `text`, поэтому номер строки
/// и поиск остаются по исходнику, а глаз видит разметку.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderedLine {
    pub text: String,
    pub runs: Vec<Run>,
}

/// Отступ вложенности списков и цитат: два пробела на уровень.
const INDENT: &str = "  ";
/// Длина горизонтальной линии: в сточном просмотре она не переносится.
const RULE_WIDTH: usize = 48;

/// Показ строки разметки: маркеры скрыты, вложенность — отступом, инлайн — кусками.
///
/// Это не CommonMark, а тот же набор, что разбирает `parse`: то, чего разбор не
/// знает, остаётся текстом как есть.
pub fn render(line: &MarkdownLine) -> RenderedLine {
    let indent = INDENT.repeat(line.indent as usize);
    let (prefix, spans) = match &line.kind {
        MarkdownKind::Blank => return RenderedLine::default(),
        // Ограда блока кода — служебная строка файла, в показе её нет.
        MarkdownKind::Code if line.spans.is_empty() => return RenderedLine::default(),
        MarkdownKind::Rule => {
            return RenderedLine {
                text: "─".repeat(RULE_WIDTH),
                runs: vec![Run {
                    text: "─".repeat(RULE_WIDTH),
                    style: RunStyle::Text,
                }],
            };
        }
        MarkdownKind::TableRow {
            cells,
            widths,
            header,
        } => return render_table_row(cells, widths, *header),
        MarkdownKind::TableRule { widths } => return render_table_rule(widths),
        MarkdownKind::Heading(_) | MarkdownKind::Text | MarkdownKind::Code => {
            (String::new(), &line.spans)
        }
        MarkdownKind::Quote => (format!("{indent}│ "), &line.spans),
        MarkdownKind::Bullet => (format!("{indent}• "), &line.spans),
        MarkdownKind::Ordered(marker) => (format!("{indent}{marker} "), &line.spans),
    };

    let mut runs = Vec::with_capacity(spans.len() + 1);
    if !prefix.is_empty() {
        runs.push(Run {
            text: prefix,
            style: RunStyle::Text,
        });
    }
    for span in spans {
        let (text, style) = match span {
            MarkdownSpan::Text(text) => (text, RunStyle::Text),
            MarkdownSpan::Strong(text) => (text, RunStyle::Strong),
            MarkdownSpan::Emphasis(text) => (text, RunStyle::Emphasis),
            MarkdownSpan::Code(text) => (text, RunStyle::Code),
            MarkdownSpan::Link(text) => (text, RunStyle::Link),
        };
        if text.is_empty() {
            continue;
        }
        runs.push(Run {
            text: text.clone(),
            style,
        });
    }
    let text = runs.iter().map(|run| run.text.as_str()).collect();
    RenderedLine { text, runs }
}

fn render_table_row(cells: &[String], widths: &[usize], header: bool) -> RenderedLine {
    let mut runs = vec![Run {
        text: "│ ".to_string(),
        style: RunStyle::Text,
    }];
    for (index, width) in widths.iter().enumerate() {
        let cell = cells.get(index).map(String::as_str).unwrap_or("");
        let mut text = cell.to_string();
        let length = text.chars().count();
        if length < *width {
            text.push_str(&" ".repeat(width - length));
        }
        runs.push(Run {
            text,
            // Шапка — единственное, что в таблице жирное: тело читается как данные.
            style: if header {
                RunStyle::Strong
            } else {
                RunStyle::Text
            },
        });
        if index + 1 < widths.len() {
            runs.push(Run {
                text: " │ ".to_string(),
                style: RunStyle::Text,
            });
        }
    }
    runs.push(Run {
        text: " │".to_string(),
        style: RunStyle::Text,
    });
    let text = runs.iter().map(|run| run.text.as_str()).collect();
    RenderedLine { text, runs }
}

fn render_table_rule(widths: &[usize]) -> RenderedLine {
    let mut text = String::from("├");
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push('┼');
        }
        text.push_str(&"─".repeat(width + 2));
    }
    text.push('┤');
    RenderedLine {
        runs: vec![Run {
            text: text.clone(),
            style: RunStyle::Text,
        }],
        text,
    }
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
        MarkdownKind::Rule | MarkdownKind::TableRule { .. } => LineClass::Rule,
        MarkdownKind::TableRow { .. } => LineClass::Plain,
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

    #[test]
    fn rendered_lines_hide_markers_and_keep_text_in_the_runs() {
        use super::{Run, RunStyle, render};

        let lines: Vec<String> = [
            "# Title",
            "- item **bold**",
            "  1. nested",
            "> quoted",
            "---",
            "```",
            "code",
            "```",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let parsed = parse(&lines);

        let title = render(&parsed[0]);
        assert_eq!(title.text, "Title", "решётка не показывается");
        let item = render(&parsed[1]);
        assert_eq!(item.text, "• item bold");
        assert_eq!(
            item.runs,
            vec![
                Run {
                    text: "• ".to_string(),
                    style: RunStyle::Text,
                },
                Run {
                    text: "item ".to_string(),
                    style: RunStyle::Text,
                },
                Run {
                    text: "bold".to_string(),
                    style: RunStyle::Strong,
                },
            ]
        );
        assert_eq!(render(&parsed[2]).text, "  1. nested");
        assert_eq!(render(&parsed[3]).text, "│ quoted");
        assert_eq!(render(&parsed[4]).text, "─".repeat(super::RULE_WIDTH));
        assert_eq!(render(&parsed[5]).text, "", "ограда кода скрыта");
        assert_eq!(render(&parsed[6]).text, "code");

        // Инвариант показа: куски — это ровно текст строки, без потерь и добавок.
        for line in &parsed {
            let rendered = render(line);
            let glued: String = rendered.runs.iter().map(|run| run.text.as_str()).collect();
            assert_eq!(glued, rendered.text, "{line:?}");
        }
    }

    #[test]
    fn tables_keep_columns_aligned_and_hide_pipes() {
        use super::{MarkdownKind, render};

        let lines: Vec<String> = [
            "| Name | Value |",
            "| --- | ---: |",
            "| a | 1 |",
            "| longer | 22 |",
            "",
            "plain | not a table",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let parsed = parse(&lines);

        assert_eq!(parsed.len(), lines.len(), "номер строки — по файлу");
        assert!(matches!(
            parsed[0].kind,
            MarkdownKind::TableRow { header: true, .. }
        ));
        assert!(matches!(parsed[1].kind, MarkdownKind::TableRule { .. }));
        assert!(matches!(
            parsed[2].kind,
            MarkdownKind::TableRow { header: false, .. }
        ));
        assert_eq!(
            parsed[5].kind,
            MarkdownKind::Text,
            "без линии под шапкой строка с `|` — просто текст"
        );

        assert_eq!(render(&parsed[0]).text, "│ Name   │ Value │");
        assert_eq!(render(&parsed[1]).text, "├────────┼───────┤");
        assert_eq!(render(&parsed[3]).text, "│ longer │ 22    │");
    }
}
