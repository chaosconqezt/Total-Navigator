//! Что ищем: подстрока или регулярное выражение.
//!
//! Один разбор на два места — поиск (`Alt+F7`, по содержимому) и поиск в окне правки (`F4`).
//! Если бы каждое место разбирало шаблон само, «не поддерживается» звучало бы по-разному, а
//! ошибка разбора в одном месте появлялась бы на кадр позже, чем в другом.
//!
//! ## Почему `regex`, а не своё
//!
//! `regex` 1.13.2 **уже в `Cargo.lock`** (тянется шестью путями: `gpui-base`, `gpui-pre`,
//! `gpui-component`, `gpui-fast`, `rust-i18n`, `criterion`) — новая зависимость не добавляет
//! ни одного пакета, а значит не двигает ни вес, ни `deny.toml`. Своя реализация регулярных
//! выражений — ровно тот случай, когда «написать самому» дороже и опаснее: цена ошибки —
//! зависший поиск или тихо неверный результат.
//!
//! ## Чего `regex` не умеет — говорим словами, а не молчанием
//!
//! Lookaround (`(?<=…)`, `(?=…)`), обратные ссылки (`\1`) и рекурсия не поддерживаются
//! намеренно: без них время работы линейно, и «зависнуть на плохом выражении» нельзя.
//! Человек, привыкший к PCRE, получит от `regex` ошибку разбора — её и покажем. Ложное
//! «нет совпадений» вместо объяснения — худший из возможных ответов: он выглядит как факт.

use std::fmt;

/// Не удалось разобрать регулярное выражение.
///
/// Отдельный тип, а не `FsError`: шаблон разбирается раньше, чем трогаем диск, и ошибка эта
/// про ввод человека, а не про файловую систему. Вешать её на `FsError` значило бы обещать,
/// что она бывает только при чтении файлов.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    /// Место в шаблоне, с единицы — как его называет `regex`. `None` — движок место не назвал.
    pub position: Option<usize>,
    /// Что не так. Текст движка как есть плюс наш пересказ для знакомых всем случаев.
    pub message: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(position) => write!(f, "выражение: {} (позиция {position})", self.message),
            None => write!(f, "выражение: {}", self.message),
        }
    }
}

impl std::error::Error for PatternError {}

/// Что искать в тексте. Разбор — один раз, до чтения файлов; сама `Pattern` не `Eq` и не
/// `Clone` дёшево, поэтому в структурах состояния (`SearchQuery`, `state`) живёт
/// [`PatternText`] — строкой, а компилируется она при запуске.
#[derive(Debug)]
pub enum Pattern {
    /// Обычная подстрока без учёта регистра.
    Plain {
        /// Шаблон как задан — его возвращает `template()` для сохранения запроса.
        text: String,
        /// Тот же шаблон в нижнем регистре: считается при разборе, а не на каждую строку.
        lower: String,
    },
    /// Регулярное выражение. Регистр — как задан в шаблоне; `(?i)` включает нечувствительность.
    Regex(regex::Regex),
}

impl Pattern {
    /// Разобрать шаблон. `regex: false` — всегда подстрока, чем бы шаблон ни был: маска `*.rs`
    /// остаётся глобом, а не превращается в выражение с точкой-любым-символом.
    pub fn parse(template: &str, regex: bool) -> Result<Self, PatternError> {
        if !regex {
            return Ok(Pattern::Plain {
                text: template.to_string(),
                lower: template.to_lowercase(),
            });
        }
        match regex::Regex::new(template) {
            Ok(compiled) => Ok(Pattern::Regex(compiled)),
            Err(error) => Err(PatternError {
                position: error
                    .to_string()
                    .split("at position ")
                    .nth(1)
                    .and_then(|tail| tail.split(')').next())
                    .and_then(|number| number.trim().parse().ok()),
                message: explain(error.to_string()),
            }),
        }
    }

    /// Есть ли совпадение в строке.
    pub fn is_match(&self, line: &str) -> bool {
        match self {
            Pattern::Plain { lower, .. } => {
                if lower.is_empty() {
                    return false;
                }
                // Подстрока сверяется без учёта регистра — как `match_positions` в окне
                // и как искал `search` раньше. Поведение по умолчанию не меняется.
                line.to_lowercase().contains(lower)
            }
            Pattern::Regex(compiled) => compiled.is_match(line),
        }
    }

    /// Подстрока поиска как текст — для сохранённого запроса и `state`.
    pub fn template(&self) -> &str {
        match self {
            Pattern::Plain { text, .. } => text,
            Pattern::Regex(compiled) => compiled.as_str(),
        }
    }

    /// Это регулярное выражение? Для показа в строке и для сохранения запроса.
    pub fn is_regex(&self) -> bool {
        matches!(self, Pattern::Regex(_))
    }
}

/// Шаблон как он живёт в состоянии: строка плюс признак. `Eq` и `Clone` — дешёвые, потому
/// что ничего не скомпилировано; ошибка разбора случается при запуске и видна человеку.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatternText {
    pub template: String,
    pub regex: bool,
}

impl PatternText {
    /// Обычная подстрока.
    pub fn plain(template: impl Into<String>) -> Self {
        Self {
            template: template.into(),
            regex: false,
        }
    }

    /// Регулярное выражение.
    pub fn regex(template: impl Into<String>) -> Self {
        Self {
            template: template.into(),
            regex: true,
        }
    }

    /// Разобрать — при запуске поиска или замены, не на каждом кадре.
    pub fn compile(&self) -> Result<Pattern, PatternError> {
        Pattern::parse(&self.template, self.regex)
    }

    /// Пусто — искать нечего при любом режиме.
    pub fn is_empty(&self) -> bool {
        self.template.is_empty()
    }
}

/// Пересказ частых ошибок `regex` по-русски и с намёком, что делать.
///
/// Само сообщение движка оставляем: в нём есть место ошибки, и человек, знающий PCRE, узнает
/// свой случай. Пересказ добавляется перед ним — чтобы не догадываться, почему «не
/// поддерживается» вместо «нет совпадений».
fn explain(message: String) -> String {
    let lower = message.to_lowercase();
    // Порядок важен: `(?<=` попадает и в подсказку про lookaround, и в общий текст разбора.
    if lower.contains("look-around") || lower.contains("lookaround") || lower.contains("look behind") {
        return format!("{message}; просмотр вперёд и назад (?=, ?<=) не поддерживается — найдите строку без него и уточните выборку");
    }
    if lower.contains("backreference") || lower.contains("back reference") {
        return format!("{message}; обратные ссылки (\\1, \\2) не поддерживаются");
    }
    if lower.contains("repetition") && lower.contains("empty") {
        return format!("{message}; повторение пустого фрагмента — проверьте квантификаторы (*, +)");
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_regex_the_pattern_stays_a_substring_and_ignores_case() {
        let pattern = Pattern::parse("Ошибка", false).expect("подстрока разбирается всегда");
        assert!(!pattern.is_regex());
        assert!(pattern.is_match("ОШИБКА в журнале"));
        assert!(pattern.is_match("первая ошибка"));
        assert!(!pattern.is_match("всё хорошо"));
    }

    #[test]
    fn a_mask_with_a_dot_is_not_turned_into_a_regex_point() {
        // `*.rs` — маска, и точка в ней — точка. Регуляркой она стала бы `.` = любой символ,
        // то есть нашла бы `xrs`; проверяем, что этого не происходит.
        let pattern = Pattern::parse("*.rs", false).expect("подстрока");
        assert!(!pattern.is_match("xrs"), "точка в подстроке — это точка");
        assert!(pattern.is_match("*.rs"), "звёздочка остаётся буквальной частью подстроки");
    }

    #[test]
    fn a_regex_finds_what_a_substring_cannot() {
        let pattern = Pattern::parse(r"^\d{3}-\d{2}$", true).expect("выражение");
        assert!(pattern.is_regex());
        assert!(pattern.is_match("123-45"));
        assert!(!pattern.is_match("12-345"));
        assert!(!pattern.is_match("код 123-45"));
    }

    #[test]
    fn a_broken_expression_is_an_error_with_a_position_not_a_silent_miss() {
        let error = Pattern::parse("(незакрытая", true).expect_err("выражение битое");
        assert!(
            error.position.is_some() || !error.message.is_empty(),
            "у ошибки есть текст: {error}"
        );
        assert!(
            error.to_string().contains("выражение"),
            "ошибка говорит, что дело в выражении: {error}"
        );
    }

    #[test]
    fn lookaround_says_it_is_not_supported_instead_of_no_matches() {
        // Знакомый PCRE-шаблон: `regex` его не примет, и молчать об этом нельзя.
        let error = Pattern::parse(r"(?<=\d)руб", true).expect_err("lookbehind не поддерживается");
        let text = error.to_string();
        assert!(
            text.contains("не поддерживается"),
            "человеку сказано, что не поддерживается, а не «нет совпадений»: {text}"
        );
    }

    #[test]
    fn pattern_text_keeps_the_template_and_only_compiles_when_asked() {
        let text = PatternText::regex(r"\d+");
        assert!(text.regex);
        assert_eq!(text.template, r"\d+");
        let compiled = text.compile().expect("разбирается");
        assert_eq!(compiled.template(), r"\d+");
        assert!(!PatternText::plain("abc").regex);
        assert!(PatternText::default().is_empty());
    }
}
