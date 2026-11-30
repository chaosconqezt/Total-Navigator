//! Классификация и окраска строк для просмотрщика.
//!
//! Модель не знает про GPUI: она отдаёт «тон» строки (уровень лога, вид
//! diff-строки) и разобранные ANSI-фрагменты. Один классификатор закрывает
//! уровни логов, `.diff` и ANSI, чтобы несколько регулярок не спорили за
//! одну строку. Цвета выбирает UI из ролей темы.

/// Уровень записи в логе.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    /// Ошибки и предупреждения — то, между чем прыгает F3.
    pub fn is_problem(self) -> bool {
        matches!(self, Self::Error | Self::Warn)
    }

    fn rank(self) -> u8 {
        match self {
            Self::Error => 4,
            Self::Warn => 3,
            Self::Info => 2,
            Self::Debug => 1,
            Self::Trace => 0,
        }
    }
}

/// Вид строки в unified diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// Заголовки файлов, `diff --git`, `index`, служебные пометки.
    Meta,
    /// Начало блока изменений `@@`.
    Hunk,
    Add,
    Remove,
}

/// Тон строки для подсветки.
///
/// Отступление от первой версии (где были только `Plain`, `Log` и `Diff`):
/// разметка Markdown даёт свой тон, чтобы заголовки и код читались в `F3`.
/// Разбор живёт в `crate::markdown`, здесь — только вид строки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineClass {
    /// Ничего особенного: обычный текст.
    #[default]
    Plain,
    Log(LogLevel),
    Diff(DiffKind),
    /// Заголовок Markdown; уровень 1–6.
    Heading(u8),
    /// Цитата `>`.
    Quote,
    /// Строка внутри блока кода.
    Code,
    /// Горизонтальная линия.
    Rule,
}

/// Классифицирует строку. В diff-файле приоритет у diff-разметки, иначе
/// строка `+ERROR` осталась бы и добавлением, и ошибкой.
pub fn classify(text: &str, diff: bool) -> LineClass {
    if diff && let Some(kind) = diff_kind(text) {
        return LineClass::Diff(kind);
    }
    match log_level(text) {
        Some(level) => LineClass::Log(level),
        None => LineClass::Plain,
    }
}

/// Ищет уровень лога без регулярных выражений и без ложных срабатываний
/// на обычной прозе: `ERROR` и `WARN` в верхнем регистре, `[error]`,
/// `level=warn`, а также `Error:` в начале строки.
pub fn log_level(text: &str) -> Option<LogLevel> {
    let mut best: Option<LogLevel> = None;
    let mut index = 0;

    while index < text.len() {
        let byte = text.as_bytes()[index];
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            let start = index;
            while index < text.len() {
                let byte = text.as_bytes()[index];
                if byte.is_ascii_alphanumeric() || byte == b'_' {
                    index += 1;
                } else {
                    break;
                }
            }
            let token = &text[start..index];
            if let Some(level) = token_level(text, start, index, token)
                && best.is_none_or(|current| level.rank() > current.rank())
            {
                best = Some(level);
            }
        } else {
            index += 1;
        }
    }

    best
}

fn token_level(text: &str, start: usize, end: usize, token: &str) -> Option<LogLevel> {
    let upper = token
        .bytes()
        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
    if upper && let Some(level) = level_from_name(token) {
        return Some(level);
    }

    let previous = text[..start].chars().next_back();
    let next = text[end..].chars().next();
    let line_start = text[..start].trim().is_empty();

    if token.bytes().all(|byte| !byte.is_ascii_uppercase()) {
        if matches!((previous, next), (Some('['), Some(']'))) {
            return level_from_name(token);
        }
        if text[..start].ends_with("level=") || text[..start].ends_with("severity=") {
            return level_from_name(token);
        }
        if line_start && next == Some(':') {
            return level_from_name(token);
        }
    }

    if line_start
        && next == Some(':')
        && token
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_uppercase())
        && token
            .chars()
            .skip(1)
            .all(|character| character.is_ascii_lowercase())
    {
        return level_from_name(token);
    }

    None
}

fn level_from_name(token: &str) -> Option<LogLevel> {
    match token.to_ascii_uppercase().as_str() {
        "ERROR" | "ERR" | "FATAL" | "CRITICAL" | "CRIT" | "PANIC" | "SEVERE" => {
            Some(LogLevel::Error)
        }
        "WARN" | "WARNING" => Some(LogLevel::Warn),
        "INFO" | "NOTICE" => Some(LogLevel::Info),
        "DEBUG" | "DBG" => Some(LogLevel::Debug),
        "TRACE" => Some(LogLevel::Trace),
        _ => None,
    }
}

fn diff_kind(text: &str) -> Option<DiffKind> {
    let text = text.trim_end();
    const META_PREFIXES: [&str; 9] = [
        "diff --git",
        "index ",
        "new file mode",
        "deleted file mode",
        "old mode",
        "new mode",
        "similarity index",
        "rename from",
        "rename to",
    ];
    if META_PREFIXES.iter().any(|prefix| text.starts_with(prefix))
        || text.starts_with("--- ")
        || text.starts_with("+++ ")
        || text.starts_with("\\ No newline")
    {
        return Some(DiffKind::Meta);
    }
    if text.starts_with("@@") {
        return Some(DiffKind::Hunk);
    }
    if text.starts_with('+') {
        return Some(DiffKind::Add);
    }
    if text.starts_with('-') {
        return Some(DiffKind::Remove);
    }
    None
}

/// Базовые цвета ANSI. Точные оттенки берутся из ролей темы в UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsiColor {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
    BrightBlack,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightMagenta,
    BrightCyan,
    BrightWhite,
}

/// Стиль одного фрагмента ANSI-строки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnsiStyle {
    pub color: Option<AnsiColor>,
    pub bold: bool,
    pub underline: bool,
}

/// Фрагмент строки с одинаковым ANSI-стилем.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsiSpan {
    pub text: String,
    pub style: AnsiStyle,
}

/// Есть ли в строке управляющие последовательности ANSI.
pub fn has_ansi(text: &str) -> bool {
    text.as_bytes().contains(&0x1b)
}

/// Убирает ANSI-последовательности, сохраняя только текст.
pub fn strip_ansi(text: &str) -> String {
    if !has_ansi(text) {
        return text.to_string();
    }
    let mut stripped = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\x1b' {
            skip_escape(&mut characters);
        } else {
            stripped.push(character);
        }
    }
    stripped
}

/// Разбирает строку на фрагменты с цветом и начертанием.
///
/// Поддерживаются SGR-коды 0/1/4/22 и 16 базовых цветов (30–37, 90–97,
/// 39). Остальные последовательности вырезаются, чтобы управляющие байты
/// не попадали в кадр. Пустые фрагменты не создаются, соседние фрагменты
/// с одинаковым стилем склеиваются.
pub fn parse_ansi(text: &str) -> Vec<AnsiSpan> {
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let mut style = AnsiStyle::default();
    let mut characters = text.chars().peekable();

    while let Some(character) = characters.next() {
        if character != '\x1b' {
            buffer.push(character);
            continue;
        }

        let mut params = None;
        if characters.peek() == Some(&'[') {
            characters.next();
            let mut sequence = String::new();
            let mut final_byte = None;
            for character in characters.by_ref() {
                if ('\x40'..='\x7e').contains(&character) {
                    final_byte = Some(character);
                    break;
                }
                sequence.push(character);
            }
            if final_byte == Some('m') {
                params = Some(sequence);
            }
        } else {
            skip_escape(&mut characters);
        }

        push_span(&mut spans, &mut buffer, style);
        if let Some(params) = params {
            apply_sgr(&mut style, &params);
        }
    }

    push_span(&mut spans, &mut buffer, style);
    spans
}

fn push_span(spans: &mut Vec<AnsiSpan>, buffer: &mut String, style: AnsiStyle) {
    if buffer.is_empty() {
        return;
    }
    let text = std::mem::take(buffer);
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.text.push_str(&text);
        return;
    }
    spans.push(AnsiSpan { text, style });
}

fn skip_escape(characters: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match characters.peek() {
        Some('[') => {
            characters.next();
            for character in characters.by_ref() {
                if ('\x40'..='\x7e').contains(&character) {
                    break;
                }
            }
        }
        Some(']') => {
            characters.next();
            for character in characters.by_ref() {
                if character == '\x07' {
                    break;
                }
            }
        }
        Some(_) => {
            characters.next();
        }
        None => {}
    }
}

fn apply_sgr(style: &mut AnsiStyle, params: &str) {
    let values: Vec<u16> = params
        .split(';')
        .map(|value| value.parse().unwrap_or(0))
        .collect();
    let values = if values.is_empty() { vec![0] } else { values };

    let mut index = 0;
    while index < values.len() {
        match values[index] {
            0 => *style = AnsiStyle::default(),
            1 => style.bold = true,
            4 => style.underline = true,
            22 => style.bold = false,
            24 => style.underline = false,
            30 => style.color = Some(AnsiColor::Black),
            31 => style.color = Some(AnsiColor::Red),
            32 => style.color = Some(AnsiColor::Green),
            33 => style.color = Some(AnsiColor::Yellow),
            34 => style.color = Some(AnsiColor::Blue),
            35 => style.color = Some(AnsiColor::Magenta),
            36 => style.color = Some(AnsiColor::Cyan),
            37 => style.color = Some(AnsiColor::White),
            39 => style.color = None,
            90 => style.color = Some(AnsiColor::BrightBlack),
            91 => style.color = Some(AnsiColor::BrightRed),
            92 => style.color = Some(AnsiColor::BrightGreen),
            93 => style.color = Some(AnsiColor::BrightYellow),
            94 => style.color = Some(AnsiColor::BrightBlue),
            95 => style.color = Some(AnsiColor::BrightMagenta),
            96 => style.color = Some(AnsiColor::BrightCyan),
            97 => style.color = Some(AnsiColor::BrightWhite),
            // 38/48 — extended color; точный оттенок вне ролей темы,
            // поэтому последовательность проглатываем, но текст оставляем.
            38 => {
                style.color = None;
                skip_extended(&values, &mut index);
            }
            48 => skip_extended(&values, &mut index),
            _ => {}
        }
        index += 1;
    }
}

/// Проглатывает параметры `38;5;n` / `38;2;r;g;b` (и то же для фона).
fn skip_extended(values: &[u16], index: &mut usize) {
    if values.get(*index + 1) == Some(&5) {
        *index += 2;
    } else if values.get(*index + 1) == Some(&2) {
        *index += 4;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnsiColor, AnsiSpan, AnsiStyle, DiffKind, LineClass, LogLevel, classify, log_level,
        parse_ansi, strip_ansi,
    };

    #[test]
    fn detects_uppercase_log_levels_without_matching_words() {
        assert_eq!(
            log_level("2026-11-29T10:00:00Z ERROR boom"),
            Some(LogLevel::Error)
        );
        assert_eq!(log_level("[WARN] disk almost full"), Some(LogLevel::Warn));
        assert_eq!(log_level("INFO ready"), Some(LogLevel::Info));
        assert_eq!(log_level("the errors are listed below"), None);
        assert_eq!(log_level("no information here"), None);
    }

    #[test]
    fn detects_bracketed_and_attached_lowercase_levels() {
        assert_eq!(
            log_level("2026-01-01 [error] failed"),
            Some(LogLevel::Error)
        );
        assert_eq!(log_level("level=warn retrying"), Some(LogLevel::Warn));
        assert_eq!(log_level("Error: cannot open"), Some(LogLevel::Error));
    }

    #[test]
    fn highest_severity_wins() {
        assert_eq!(
            log_level("INFO request failed with ERROR"),
            Some(LogLevel::Error)
        );
    }

    #[test]
    fn diff_mode_keeps_headers_apart_from_added_lines() {
        assert_eq!(
            classify("+++ b/src/main.rs", true),
            LineClass::Diff(DiffKind::Meta)
        );
        assert_eq!(
            classify("--- a/src/main.rs", true),
            LineClass::Diff(DiffKind::Meta)
        );
        assert_eq!(
            classify("@@ -1,2 +1,3 @@", true),
            LineClass::Diff(DiffKind::Hunk)
        );
        assert_eq!(
            classify("+ERROR added", true),
            LineClass::Diff(DiffKind::Add)
        );
        assert_eq!(
            classify("-ERROR removed", true),
            LineClass::Diff(DiffKind::Remove)
        );
        assert_eq!(classify(" unchanged", true), LineClass::Plain);
        assert_eq!(
            classify(" ERROR unchanged", true),
            LineClass::Log(LogLevel::Error)
        );
        assert_eq!(
            classify("+ERROR added", false),
            LineClass::Log(LogLevel::Error)
        );
    }

    #[test]
    fn ansi_spans_split_by_style_and_reset() {
        let spans = parse_ansi("\x1b[31mERROR\x1b[0m ok");
        assert_eq!(
            spans,
            vec![
                AnsiSpan {
                    text: "ERROR".to_string(),
                    style: AnsiStyle {
                        color: Some(AnsiColor::Red),
                        ..AnsiStyle::default()
                    },
                },
                AnsiSpan {
                    text: " ok".to_string(),
                    style: AnsiStyle::default(),
                },
            ]
        );
    }

    #[test]
    fn ansi_bold_and_underline_are_parsed() {
        let spans = parse_ansi("\x1b[1;4;92mOK\x1b[22;24m done");
        assert_eq!(spans[0].text, "OK");
        assert!(spans[0].style.bold);
        assert!(spans[0].style.underline);
        assert_eq!(spans[0].style.color, Some(AnsiColor::BrightGreen));
        assert!(!spans[1].style.bold);
        assert!(!spans[1].style.underline);
    }

    #[test]
    fn extended_colors_fall_back_without_keeping_a_stale_color() {
        let spans = parse_ansi("\x1b[31ma\x1b[38;5;200mb");
        assert_eq!(spans[0].style.color, Some(AnsiColor::Red));
        assert_eq!(spans[1].text, "b");
        assert_eq!(spans[1].style.color, None);
    }

    #[test]
    fn unknown_sequences_are_removed_and_text_is_kept() {
        assert_eq!(strip_ansi("a\x1b[2Jb\x1b[31mc"), "abc");
        assert_eq!(
            parse_ansi("a\x1b[2Jb"),
            vec![AnsiSpan {
                text: "ab".to_string(),
                style: AnsiStyle::default(),
            }]
        );
        assert_eq!(
            parse_ansi("a\x1b]0;title\x07b"),
            vec![AnsiSpan {
                text: "ab".to_string(),
                style: AnsiStyle::default(),
            }]
        );
    }
}
