//! Лёгкий построчный разбор Markdown для просмотрщика.
//! Это не CommonMark: только то, что встречается в README, заметках и документации — заголовки,
//! списки, цитаты, блоки кода, линии, таблицы и инлайн (`**`, `*`, `` ` ``, ссылки). HTML и
//! вложенные блоки намеренно не разбираются. Разбор не знает про UI.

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
    TableRule {
        widths: Vec<usize>,
    },
}

/// Инлайн-фрагмент строки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownSpan {
    Text(String),
    Strong(String),
    Emphasis(String),
    Strike(String),
    Code(String),
    Link(String),
}

/// Разметка, которую правка вставляет в текст (`Ctrl+B` и меню «Markdown»).
/// Здесь только само письмо: разбор и отрисовка — выше, в `parse`/`render`. Маркеры живут
/// данными, чтобы меню окна, панель инструментов и дверь протокола брали их из одного места.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MdMark {
    Bold,
    Italic,
    Strike,
    Code,
    CodeBlock,
    Heading,
    List,
    NumberList,
    Quote,
    Link,
    Rule,
}

/// Все маркеры в порядке панели инструментов.
pub const MD_MARKS: &[MdMark] = &[
    MdMark::Bold,
    MdMark::Italic,
    MdMark::Strike,
    MdMark::Code,
    MdMark::CodeBlock,
    MdMark::Heading,
    MdMark::List,
    MdMark::NumberList,
    MdMark::Quote,
    MdMark::Link,
    MdMark::Rule,
];

impl MdMark {
    /// Идентификатор для протокола и меню (`edit md bold`).
    pub fn id(self) -> &'static str {
        match self {
            MdMark::Bold => "bold",
            MdMark::Italic => "italic",
            MdMark::Strike => "strike",
            MdMark::Code => "code",
            MdMark::CodeBlock => "code-block",
            MdMark::Heading => "heading",
            MdMark::List => "list",
            MdMark::NumberList => "number-list",
            MdMark::Quote => "quote",
            MdMark::Link => "link",
            MdMark::Rule => "rule",
        }
    }

    /// Подпись кнопки: короткая, как на панели инструментов блокнота.
    pub fn label(self) -> &'static str {
        match self {
            MdMark::Bold => "Ж",
            MdMark::Italic => "К",
            MdMark::Strike => "З",
            MdMark::Code => "</>",
            MdMark::CodeBlock => "```",
            MdMark::Heading => "H1",
            MdMark::List => "•",
            MdMark::NumberList => "1.",
            MdMark::Quote => "❝",
            MdMark::Link => "🔗",
            MdMark::Rule => "—",
        }
    }

    /// Длинная подпись для меню окна.
    pub fn title(self) -> &'static str {
        match self {
            MdMark::Bold => "Жирный",
            MdMark::Italic => "Курсив",
            MdMark::Strike => "Зачёркнутый",
            MdMark::Code => "Код в строке",
            MdMark::CodeBlock => "Блок кода",
            MdMark::Heading => "Заголовок",
            MdMark::List => "Список",
            MdMark::NumberList => "Нумерованный список",
            MdMark::Quote => "Цитата",
            MdMark::Link => "Ссылка",
            MdMark::Rule => "Разделитель",
        }
    }

    pub fn parse(id: &str) -> Option<MdMark> {
        MD_MARKS.iter().copied().find(|mark| mark.id() == id)
    }

    /// Что вставить вокруг выделения (и вокруг пустого места, если его нет).
    pub fn wrap(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            MdMark::Bold => ("**", "**"),
            MdMark::Italic => ("*", "*"),
            MdMark::Strike => ("~~", "~~"),
            MdMark::Code => ("`", "`"),
            MdMark::CodeBlock => ("```\n", "\n```"),
            MdMark::Link => ("[", "](адрес)"),
            _ => return None,
        })
    }

    /// Как маркер выглядит в тексте — для шпаргалки (`help::markdown_sheet`).
    /// Всё, что можно показать буквально, показано в обратных кавычках: разбор такие куски не
    /// трогает, и человек видит ровно то, что набирает. У маркеров из кавычек образца быть не
    /// может — они описаны словами.
    pub fn sample(self) -> &'static str {
        match self {
            MdMark::Bold => "`**текст**`",
            MdMark::Italic => "`*текст*`",
            MdMark::Strike => "`~~текст~~`",
            MdMark::Code => "одна обратная кавычка с двух сторон",
            MdMark::CodeBlock => "три обратные кавычки с двух сторон",
            MdMark::Heading => "`# текст` — от одной решётки до шести",
            MdMark::List => "`- пункт`",
            MdMark::NumberList => "`1. пункт`",
            MdMark::Quote => "`> текст`",
            MdMark::Link => "`[текст](адрес)`",
            MdMark::Rule => "`---` отдельной строкой",
        }
    }

    /// Что поставить в начало строки (или снять с неё).
    pub fn line_prefix(self) -> Option<&'static str> {
        Some(match self {
            MdMark::Heading => "# ",
            MdMark::List => "- ",
            MdMark::NumberList => "1. ",
            MdMark::Quote => "> ",
            _ => return None,
        })
    }
}

/// Разбирает строки файла. Длина результата всегда равна длине входа, чтобы номер строки
/// в просмотрщике совпадал с файлом.
pub fn parse(lines: &[String]) -> Vec<MarkdownLine> {
    let mut parsed = Vec::with_capacity(lines.len());
    let mut fence = None;
    let mut index = 0;

    while index < lines.len() {
        let raw = &lines[index];
        let trimmed = raw.trim_start();
        if let Some((marker, open_len)) = fence {
            if is_fence(trimmed, marker, open_len) {
                fence = None;
                parsed.push(code_marker());
            } else {
                parsed.push(code_line(raw));
            }
            index += 1;
            continue;
        }
        if let Some((marker, open_len)) = fence_marker(trimmed) {
            fence = Some((marker, open_len));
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

/// Конец таблицы (не включая): шапка, линия под ней и строки с `|` подряд.
/// Число ячеек у строк тела может отличаться от шапки (как в GFM): короткая
/// строка дополняется пустыми ячейками, лишнее сливается в последнюю —
/// одна строка с неэкранированным `|` в прозе больше не обрывает таблицу
/// и не оставляет её хвост сырым текстом. `None` — обычный текст.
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
        if table_cells(line).is_none() {
            break;
        }
        end += 1;
    }
    Some(end)
}

/// Складывает блок таблицы в те же по длине строки: шапка, линия, тело.
fn push_table(block: &[String], parsed: &mut Vec<MarkdownLine>) {
    let Some(header) = block.first().and_then(|line| table_cells(line)) else {
        // Шапка не разобралась — таблицы нет, но и строки терять нельзя: их число обязано совпасть с
        // числом строк файла, по нему просмотр считает номера и ставит маркер ошибки. Раньше блок молча
        // исчезал, а `index` уже стоял за ним (B4).
        parsed.extend(block.iter().map(|line| parse_line(line)));
        return;
    };
    let columns = header.len();
    let mut rows: Vec<Vec<String>> = vec![fit_cells(
        header.iter().map(|cell| plain_inline(cell)).collect(),
        columns,
    )];
    for line in block.iter().skip(2) {
        if let Some(cells) = table_cells(line) {
            rows.push(fit_cells(
                cells.iter().map(|cell| plain_inline(cell)).collect(),
                columns,
            ));
        }
    }
    let mut widths = vec![0usize; columns];
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    // Ширины — настоящие максимумы ячеек, без потолка: обрезка «…» здесь теряла текст
    // безвозвратно и в окне, и в протоколе. Под ширину окна таблицу пересобирает
    // показ (`render_table_row_fit`): колонки сжимаются пропорционально, а текст
    // ячеек переносится внутри своих колонок — таблица не режется поперёк.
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

/// Строка таблицы под число колонок шапки: недостающие ячейки — пустые,
/// лишние сливаются в последнюю через ` | ` — текст не теряется, а таблица
/// не разваливается на первой же строке с неэкранированным `|` в прозе.
fn fit_cells(mut cells: Vec<String>, columns: usize) -> Vec<String> {
    if columns == 0 {
        return Vec::new();
    }
    if cells.len() > columns {
        let tail = cells.split_off(columns - 1);
        cells.push(tail.join(" | "));
    }
    while cells.len() < columns {
        cells.push(String::new());
    }
    cells
}

/// Ячейки строки таблицы: без крайних `|`, с обрезанными пробелами.
/// Разделитель `|` внутри обратных кавычек или экранированный `\|` не режет ячейку.
fn table_cells(line: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = line.trim().chars().collect();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut index = 0;
    let mut code_ticks = 0;
    let mut separators = 0;

    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && code_ticks == 0 && index + 1 < chars.len() {
            // Keep the escape for the inline parser. In particular, an even
            // number of backslashes does not escape the next separator.
            cell.push(ch);
            cell.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if ch == '`' {
            let count = chars[index..].iter().take_while(|ch| **ch == '`').count();
            if code_ticks == count {
                code_ticks = 0;
            } else if code_ticks == 0 {
                // An unmatched opening run is literal, not an unclosed code
                // span that swallows every following table separator.
                let mut after = index + count;
                while after < chars.len() {
                    if chars[after] != '`' {
                        after += 1;
                        continue;
                    }
                    let next = chars[after..].iter().take_while(|ch| **ch == '`').count();
                    if next == count {
                        code_ticks = count;
                        break;
                    }
                    after += next;
                }
            }
            cell.extend(std::iter::repeat_n('`', count));
            index += count;
            continue;
        }
        if ch == '|' && code_ticks == 0 {
            separators += 1;
            if index != 0 {
                cells.push(cell.trim().to_string());
                cell.clear();
            }
            index += 1;
            if index == chars.len() {
                return Some(cells);
            }
            continue;
        }
        cell.push(ch);
        index += 1;
    }
    if separators == 0 {
        return None;
    }
    cells.push(cell.trim().to_string());
    Some(cells)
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
            | MarkdownSpan::Strike(text)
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
    let body = match rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t')) {
        Some(rest) => rest,
        None if rest.is_empty() => "",
        None => return None,
    };
    let trimmed_end = body.trim_end();
    let without_trailing = trimmed_end.trim_end_matches('#');
    let clean = if without_trailing.len() < trimmed_end.len()
        && (without_trailing.is_empty() || without_trailing.ends_with([' ', '\t']))
    {
        without_trailing.trim_end()
    } else {
        body
    };
    Some((hashes as u8, clean))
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
            if let Some(rest) = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('\t')) {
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

fn fence_marker(text: &str) -> Option<(char, usize)> {
    let marker = text.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let count = text.chars().take_while(|ch| *ch == marker).count();
    (count >= 3).then_some((marker, count))
}

fn is_fence(text: &str, marker: char, min_len: usize) -> bool {
    let count = text.chars().take_while(|ch| *ch == marker).count();
    count >= min_len && text[count * marker.len_utf8()..].trim().is_empty()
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
    let mut offset = 0usize;

    while offset < text.len() {
        let rest = &text[offset..];
        let prev_char = text[..offset].chars().next_back();
        if let Some(after_slash) = rest.strip_prefix('\\') {
            let mut after = after_slash.chars();
            if let Some(escaped) = after.next()
                && matches!(
                    escaped,
                    '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '~' | '#' | '|' | '-' | '!'
                )
            {
                buffer.push(escaped);
                offset += 1 + escaped.len_utf8();
                continue;
            }
        }
        if let Some((span, consumed)) = next_span(rest, prev_char) {
            push_text(&mut buffer, &mut spans);
            spans.push(span);
            offset += consumed;
        } else if let Some(character) = rest.chars().next() {
            buffer.push(character);
            offset += character.len_utf8();
        } else {
            break;
        }
    }

    push_text(&mut buffer, &mut spans);
    spans
}

fn is_word_char(ch: Option<char>) -> bool {
    ch.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn push_text(buffer: &mut String, spans: &mut Vec<MarkdownSpan>) {
    if buffer.is_empty() {
        return;
    }
    spans.push(MarkdownSpan::Text(std::mem::take(buffer)));
}

fn find_closing_paren(text: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn next_span(text: &str, prev_char: Option<char>) -> Option<(MarkdownSpan, usize)> {
    // Инлайн-код: одна или несколько обратных кавычек (закрытие тем же числом кавычек).
    if text.starts_with('`') {
        let ticks = text.chars().take_while(|ch| *ch == '`').count();
        let fence = &text[..ticks];
        let rest = &text[ticks..];
        let mut search_from = 0usize;
        while let Some(pos) = rest[search_from..].find(fence) {
            let end = search_from + pos;
            let after_end = &rest[end + ticks..];
            if !after_end.starts_with('`') && end > 0 {
                // CommonMark removes exactly one surrounding space only when
                // both sides have one and the contents are not all spaces.
                let inner = &rest[..end];
                let code = if inner.starts_with(' ')
                    && inner.ends_with(' ')
                    && inner.chars().any(|ch| ch != ' ')
                {
                    &inner[1..inner.len() - 1]
                } else {
                    inner
                };
                return Some((MarkdownSpan::Code(code.to_string()), ticks + end + ticks));
            }
            let skip = rest[end..].chars().take_while(|ch| *ch == '`').count();
            search_from = end + skip;
        }
    }

    // Зачёркивание `~~текст~~` (соответствует `MdMark::Strike`).
    if let Some(rest) = text.strip_prefix("~~")
        && let Some(end) = rest.find("~~")
        && end > 0
    {
        return Some((MarkdownSpan::Strike(rest[..end].to_string()), 2 + end + 2));
    }

    for marker in ["**", "__"] {
        if let Some(rest) = text.strip_prefix(marker) {
            if marker == "__" && is_word_char(prev_char) {
                continue;
            }
            if let Some(end) = rest.find(marker)
                && end > 0
            {
                let next_char = rest[end + marker.len()..].chars().next();
                if marker == "__" && is_word_char(next_char) {
                    continue;
                }
                return Some((
                    MarkdownSpan::Strong(rest[..end].to_string()),
                    marker.len() + end + marker.len(),
                ));
            }
        }
    }

    for marker in ['*', '_'] {
        if let Some(rest) = text.strip_prefix(marker) {
            if marker == '_' && is_word_char(prev_char) {
                continue;
            }
            if let Some(end) = rest.find(marker)
                && end > 0
            {
                let inner = &rest[..end];
                let next_char = rest[end + 1..].chars().next();
                if marker == '_' && is_word_char(next_char) {
                    continue;
                }
                if !inner.starts_with(' ') && !inner.ends_with(' ') {
                    return Some((MarkdownSpan::Emphasis(inner.to_string()), end + 2));
                }
            }
        }
    }

    // Картинка `![alt](url)` или ссылка `[label](url)` с поддержкой вложенных скобок в URL.
    let (link_prefix, rest) = if let Some(rest) = text.strip_prefix("![") {
        (2usize, Some(rest))
    } else if let Some(rest) = text.strip_prefix('[') {
        (1usize, Some(rest))
    } else {
        (0usize, None)
    };
    if let Some(rest) = rest
        && let Some(close) = rest.find("](")
        && close > 0
    {
        let after = &rest[close + 2..];
        if let Some(end) = find_closing_paren(after) {
            let label = &rest[..close];
            return Some((
                MarkdownSpan::Link(label.to_string()),
                link_prefix + close + 2 + end + 1,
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
    Strike,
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

/// Показ строки разметки: маркеры скрыты, вложенность — отступом, инлайн — кусками. Это не
/// CommonMark, а тот же набор, что разбирает `parse`: чего разбор не знает, остаётся текстом.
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
            MarkdownSpan::Strike(text) => (text, RunStyle::Strike),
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
        let length = cell.chars().count();
        // Ячейка длиннее своей ширины обрезается с «…»: из `push_table` ширина всегда
        // не меньше самой длинной ячейки, так что ветка — страховка для ручных линий,
        // иначе строка таблицы была бы шире своей линии-разделителя.
        let mut text = if length > *width {
            if *width == 0 {
                String::new()
            } else if *width == 1 {
                "…".to_string()
            } else {
                let mut cut: String = cell.chars().take(width - 1).collect();
                cut.push('…');
                cut
            }
        } else {
            cell.to_string()
        };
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

/// Ширины колонок под бюджет знаков окна — «водяной» уровень: колонки уже
/// своей доли бюджета сохраняют естественную ширину, остаток бюджета делят
/// широкие. Чистая пропорция здесь плоха: узкая колонка команд (`state`)
/// получала 3 знака и рвалась по буквам, пока проза забирала всё остальное.
fn fit_widths(widths: &[usize], cols: usize) -> Vec<usize> {
    let cols = cols.max(1);
    let count = widths.len();
    if count == 0 {
        return Vec::new();
    }
    // Границы `│ ячейка │`: левый край, разделители между колонками, правый край.
    let overhead = 3 * count + 1;
    let avail = cols.saturating_sub(overhead);
    let total: usize = widths.iter().sum();
    if total <= avail || avail == 0 {
        return widths.to_vec();
    }
    let mut fitted = vec![0usize; count];
    let mut pool: Vec<usize> = (0..count).collect();
    let mut budget = avail;
    while !pool.is_empty() {
        let fair = budget / pool.len();
        let small: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|index| widths[*index] <= fair)
            .collect();
        if small.is_empty() {
            // Все шире своей доли: делим поровну, остаток — самым широким.
            let share = budget / pool.len();
            for index in &pool {
                fitted[*index] = share;
            }
            let mut leftover = budget - share * pool.len();
            let mut by_width = pool.clone();
            by_width.sort_by_key(|index| std::cmp::Reverse(widths[*index]));
            for index in by_width {
                if leftover == 0 {
                    break;
                }
                fitted[index] += 1;
                leftover -= 1;
            }
            break;
        }
        for index in &small {
            fitted[*index] = widths[*index];
            budget -= widths[*index];
        }
        pool.retain(|index| !small.contains(index));
    }
    // Бюджет меньше числа колонок — окно уже таблицы физически: по одному
    // знаку каждой непустой колонке, чтобы ни одна не исчезла совсем.
    for (index, width) in fitted.iter_mut().enumerate() {
        if *width == 0 && widths[index] > 0 {
            *width = 1;
        }
    }
    fitted
}

/// Ячейка, перенесённая по словам под ширину колонки; слово длиннее колонки
/// режется по знакам. Пустая ячейка — одна пустая строка, чтобы у строки
/// таблицы всегда была хотя бы одна подстрока.
fn wrap_cell(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if word.chars().count() > width {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let chars: Vec<char> = word.chars().collect();
            for chunk in chars.chunks(width) {
                let piece: String = chunk.iter().collect();
                if piece.chars().count() == width {
                    lines.push(piece);
                } else {
                    current = piece;
                }
            }
            continue;
        }
        let needed = if current.is_empty() {
            word.chars().count()
        } else {
            current.chars().count() + 1 + word.chars().count()
        };
        if needed > width {
            lines.push(std::mem::take(&mut current));
            current = word.to_string();
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// Строка таблицы под бюджет знаков окна (`cols`): колонки у́же естественных,
/// текст ячеек перенесён внутри своих колонок. Строк столько, сколько нужно
/// самой высокой ячейке; остальные в строке пустые, но границы на месте.
/// Это показ окну; `render` без бюджета остаётся полным — по нему копируют.
pub fn render_table_row_fit(
    cells: &[String],
    widths: &[usize],
    header: bool,
    cols: usize,
) -> Vec<RenderedLine> {
    let fitted = fit_widths(widths, cols);
    let mut wrapped: Vec<Vec<String>> = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let width = fitted.get(index).copied().unwrap_or(0);
            wrap_cell(cell, width)
        })
        .collect();
    while wrapped.len() < fitted.len() {
        wrapped.push(vec![String::new()]);
    }
    let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
    (0..height)
        .map(|line_index| {
            let slice: Vec<String> = wrapped
                .iter()
                .map(|cell| cell.get(line_index).cloned().unwrap_or_default())
                .collect();
            render_table_row(&slice, &fitted, header)
        })
        .collect()
}

/// Линия-разделитель таблицы под тот же бюджет, что и строки (`render_table_row_fit`):
/// иначе линия была бы шире строк и колонки разъезжались бы именно на ней.
pub fn render_table_rule_fit(widths: &[usize], cols: usize) -> RenderedLine {
    render_table_rule(&fit_widths(widths, cols))
}

/// Тон строки для просмотрщика: разметка решает, как строка выглядит в `F3`. Тон отдаётся
/// только там, где он что-то значит: обычный текст, пункты списков и пустые строки — `Plain`.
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

/// Заголовок документа — строка оглавления (`Ctrl+J` в просмотре).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heading {
    /// Номер строки **с единицы** — как в просмотре и в файле.
    pub line: usize,
    /// Уровень от 1 до 6: сколько решёток.
    pub level: u8,
    /// Текст без решёток и без инлайновых маркеров.
    pub text: String,
}

impl Heading {
    /// Подпись строки оглавления: заголовок и номер строки.
    pub fn label(&self) -> String {
        format!("{} — строка {}", self.text, self.line)
    }
}

/// Оглавление разобранного документа: только настоящие заголовки. Идём по разбору, а не по
/// строкам: `# ` внутри блока кода — код, и в оглавление он не попадает.
pub fn outline_from(markup: &[MarkdownLine]) -> Vec<Heading> {
    markup
        .iter()
        .enumerate()
        .filter_map(|(index, line)| match &line.kind {
            MarkdownKind::Heading(level) => {
                let text: String = line
                    .spans
                    .iter()
                    .map(|span| match span {
                        MarkdownSpan::Text(text)
                        | MarkdownSpan::Strong(text)
                        | MarkdownSpan::Emphasis(text)
                        | MarkdownSpan::Strike(text)
                        | MarkdownSpan::Code(text)
                        | MarkdownSpan::Link(text) => text.as_str(),
                    })
                    .collect::<String>()
                    .trim()
                    .to_string();
                Some(Heading {
                    line: index + 1,
                    level: *level,
                    text,
                })
            }
            _ => None,
        })
        .collect()
}

/// Оглавление по строкам файла: разбор и оглавление одной дверью.
pub fn outline(lines: &[String]) -> Vec<Heading> {
    outline_from(&parse(lines))
}

#[cfg(test)]
mod tests {
    use super::{MarkdownKind, MarkdownSpan, line_class, outline, outline_from, parse};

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
    fn every_input_line_becomes_exactly_one_parsed_line() {
        // Число разобранных строк обязано совпадать с числом строк файла: по нему просмотр считает
        // номера и ставит маркер ошибки. Раньше таблица без разобравшейся шапки возвращалась из
        // `push_table` раньше времени, а `index` уже стоял за ней — строки исчезали, нумерация съезжала.
        let blocks: Vec<Vec<&str>> = vec![
            // Настоящая таблица: шапка, линия, две строки.
            vec!["| a | b |", "| --- | --- |", "| 1 | 2 |", "| 3 | 4 |"],
            // Похоже на таблицу, но линии-разделителя нет — обычный текст.
            vec!["| a | b |", "| 1 | 2 |"],
            // Разделитель есть, но число колонок другое: таблица не начинается.
            vec!["| a | b |", "| --- |", "| 1 | 2 |"],
            // Текст вокруг таблицы: важно, что до и после тоже на месте.
            vec!["до", "| a |", "| --- |", "| 1 |", "после"],
        ];
        for block in blocks {
            let lines: Vec<String> = block.iter().map(|line| line.to_string()).collect();
            let parsed = parse(&lines);
            assert_eq!(
                parsed.len(),
                lines.len(),
                "блок {block:?}: разобрано {}, строк {}",
                parsed.len(),
                lines.len()
            );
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
    fn inline_code_keeps_significant_spaces_and_matching_tick_lengths() {
        let parsed = parse(&[String::from("``  a ` b  `` and ` x ` and `   `")]);
        assert_eq!(
            parsed[0].spans,
            vec![
                MarkdownSpan::Code(" a ` b ".to_string()),
                MarkdownSpan::Text(" and ".to_string()),
                MarkdownSpan::Code("x".to_string()),
                MarkdownSpan::Text(" and ".to_string()),
                MarkdownSpan::Code("   ".to_string()),
            ]
        );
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

    #[test]
    fn a_long_cell_is_shown_in_full_and_the_rule_matches_it() {
        use super::{MarkdownKind, render};

        // Длинная ячейка показывается целиком: ширина колонки — настоящий максимум,
        // а строку и линию-разделитель держит равной та же ширина, не обрезка текста.
        let long = "a".repeat(45);
        let lines: Vec<String> = vec![
            "| Name | Value |".to_string(),
            "| --- | ---: |".to_string(),
            format!("| {long} | 1 |"),
        ];
        let parsed = parse(&lines);
        assert!(matches!(
            parsed[2].kind,
            MarkdownKind::TableRow { header: false, .. }
        ));

        let row = render(&parsed[2]).text;
        let rule = render(&parsed[1]).text;
        assert_eq!(
            row.chars().count(),
            rule.chars().count(),
            "строка и линия одной ширины: {row:?} / {rule:?}"
        );
        assert!(
            row.contains(&long),
            "длинная ячейка показана целиком: {row}"
        );
        assert!(!row.contains('…'), "текст не обрезан: {row}");
    }

    #[test]
    fn a_ragged_row_does_not_end_the_table() {
        use super::{MarkdownKind, parse};
        // Строки с чужим числом ячеек — обычное дело в живой прозе (`|` в тексте
        // вне кода): таблица продолжается, лишнее сливается в последнюю ячейку,
        // недостающее дополняется пустыми. Раньше первая же такая строка
        // обрывала таблицу, и хвост файла печатался сырым исходником.
        let document = parse(&lines(
            "| A | B |\n| --- | --- |\n| 1 | x | y |\n| 2 |\n| 3 | z |\n",
        ));
        assert_eq!(document.len(), 6, "номер строки — по файлу: {document:?}");
        for row in [&document[2], &document[3], &document[4]] {
            assert!(
                matches!(row.kind, MarkdownKind::TableRow { header: false, .. }),
                "строка таблицы: {row:?}"
            );
        }
        assert!(
            matches!(&document[2].kind, MarkdownKind::TableRow { cells, .. } if cells == &vec!["1".to_string(), "x | y".to_string()]),
            "лишнее слито в последнюю ячейку: {:?}",
            document[2].kind
        );
        assert!(
            matches!(&document[3].kind, MarkdownKind::TableRow { cells, .. } if cells == &vec!["2".to_string(), String::new()]),
            "недостающее дополнено пустой ячейкой: {:?}",
            document[3].kind
        );
    }

    #[test]
    fn fitted_table_rows_stay_inside_the_window_budget() {
        use super::{MarkdownKind, parse, render_table_row_fit, render_table_rule_fit};
        let document = parse(&lines(
            "| Короткая | Длинный заголовок колонки |\n| --- | --- |\n| текст ячейки подлиннее одной строки | 2 |\n",
        ));
        let MarkdownKind::TableRow {
            cells,
            widths,
            header,
        } = &document[2].kind
        else {
            panic!("строка таблицы: {:?}", document[2].kind);
        };
        let fitted = render_table_row_fit(cells, widths, *header, 40);
        assert!(
            fitted.len() > 1,
            "ячейка перенесена внутри колонки: {fitted:?}"
        );
        assert!(
            fitted.iter().all(|line| line.text.chars().count() <= 40),
            "строка в бюджете окна: {:?}",
            fitted
                .iter()
                .map(|line| line.text.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            fitted
                .iter()
                .all(|line| line.text.starts_with('│') && line.text.ends_with('│')),
            "границы на месте у каждой части: {fitted:?}"
        );
        let MarkdownKind::TableRule { widths } = &document[1].kind else {
            panic!("линия таблицы: {:?}", document[1].kind);
        };
        let rule = render_table_rule_fit(widths, 40);
        assert_eq!(
            rule.text.chars().count(),
            fitted[0].text.chars().count(),
            "линия и строка одной ширины: {} / {}",
            rule.text,
            fitted[0].text
        );
    }

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    #[test]
    fn the_outline_keeps_headings_with_their_lines_and_levels() {
        let document = lines("# Начало\n\nтекст\n\n## Первый раздел\n\n### Глубже\n");
        let headings = outline(&document);
        assert_eq!(headings.len(), 3);
        assert_eq!(headings[0].text, "Начало");
        assert_eq!(headings[0].level, 1);
        assert_eq!(headings[0].line, 1);
        assert_eq!(headings[1].text, "Первый раздел");
        assert_eq!(headings[1].level, 2);
        assert_eq!(headings[1].line, 5);
        assert_eq!(headings[2].level, 3);
        assert_eq!(headings[2].label(), "Глубже — строка 7");
    }

    #[test]
    fn a_hash_inside_a_code_fence_is_not_a_heading() {
        let document = lines("```\n# не заголовок\n```\n# настоящий\n");
        let headings = outline(&document);
        assert_eq!(headings.len(), 1);
        assert_eq!(headings[0].text, "настоящий");
        assert_eq!(headings[0].line, 4);
    }

    #[test]
    fn heading_text_comes_without_markers_or_backticks() {
        let document = lines("## **Жирный** и `код`\n");
        let headings = outline(&document);
        assert_eq!(headings.len(), 1);
        assert_eq!(headings[0].text, "Жирный и код");
    }

    #[test]
    fn a_plain_text_file_has_no_outline() {
        assert!(outline(&lines("просто текст\nещё строка\n")).is_empty());
        assert!(outline_from(&[]).is_empty());
    }

    #[test]
    fn every_mark_says_how_it_is_written() {
        use super::MD_MARKS;
        for mark in MD_MARKS {
            let sample = mark.sample();
            assert!(
                !sample.trim().is_empty(),
                "у маркера {} нет образца",
                mark.id()
            );
            // Образец в обратных кавычках не должен содержать их внутри: иначе
            // разбор закроет кусок раньше времени и шпаргалка поедет.
            if sample.starts_with('`') && sample.ends_with('`') && sample.len() > 2 {
                assert!(
                    !sample[1..sample.len() - 1].contains('`'),
                    "образец {} ломает кусок кода",
                    mark.id()
                );
            }
        }
    }

    #[test]
    fn snake_case_is_not_emphasis_and_strike_and_escapes_work() {
        let document = parse(&lines(
            "my_var_name и my__foo__bar не курсив, а _курсив_ и ~~зачёркнутый~~ и \\*звёздочка\\*\n",
        ));
        assert_eq!(
            document[0].spans,
            vec![
                MarkdownSpan::Text("my_var_name и my__foo__bar не курсив, а ".to_string()),
                MarkdownSpan::Emphasis("курсив".to_string()),
                MarkdownSpan::Text(" и ".to_string()),
                MarkdownSpan::Strike("зачёркнутый".to_string()),
                MarkdownSpan::Text(" и *звёздочка*".to_string()),
            ]
        );
    }

    #[test]
    fn links_with_nested_parens_images_and_double_backticks_parse_cleanly() {
        let document = parse(&lines(
            "[Rust](https://en.wikipedia.org/wiki/Rust_(lang)) ![pic](a.png) ``a ` b``\n",
        ));
        assert_eq!(
            document[0].spans,
            vec![
                MarkdownSpan::Link("Rust".to_string()),
                MarkdownSpan::Text(" ".to_string()),
                MarkdownSpan::Link("pic".to_string()),
                MarkdownSpan::Text(" ".to_string()),
                MarkdownSpan::Code("a ` b".to_string()),
            ]
        );
    }

    #[test]
    fn four_backtick_fence_is_not_closed_by_three_and_table_keeps_escaped_pipes() {
        let document = parse(&lines(
            "````md\n```\n````\n| col | code |\n| --- | --- |\n| a\\|b | `x|y` |\n",
        ));
        assert_eq!(document[0].kind, MarkdownKind::Code);
        assert_eq!(document[1].kind, MarkdownKind::Code);
        assert_eq!(
            document[1].spans,
            vec![MarkdownSpan::Text("```".to_string())]
        );
        assert_eq!(document[2].kind, MarkdownKind::Code);
        assert!(matches!(
            &document[5].kind,
            MarkdownKind::TableRow { cells, .. } if cells == &vec!["a|b".to_string(), "x|y".to_string()]
        ));
    }
    #[test]
    fn table_code_delimiters_and_escaped_pipes_are_split_without_losing_cells() {
        let document = parse(&lines(
            "| A | B | C |\n| --- | --- | --- |\n| ``x`|y`` | a\\|b | two\\\\|tail |\n",
        ));
        let MarkdownKind::TableRow { cells, .. } = &document[2].kind else {
            panic!("not a table row: {:?}", document[2]);
        };
        assert_eq!(cells[0], "x`|y");
        assert_eq!(cells[1], "a|b");
        assert_eq!(cells[2], "two\\ | tail");
        assert_eq!(document.len(), 4);
    }

    #[test]
    fn unmatched_code_delimiter_does_not_hide_the_next_separator() {
        let document = parse(&lines("| A | B |\n| - | - |\n| `open | second |\n"));
        assert!(
            matches!(&document[2].kind, MarkdownKind::TableRow { cells, .. }
            if cells == &vec!["`open".to_string(), "second".to_string()])
        );
    }
}
