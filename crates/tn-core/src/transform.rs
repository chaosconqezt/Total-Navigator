//! Преобразования текста в правке: регистр, сортировка, пробелы, JSON, комментарии.
//! Только функция от текста к тексту — ни курсора, ни окна: так их видно в тестах без диска и
//! экрана, а `Buffer` остаётся единственным местом, где двигается каретка и пишется журнал отмены.
//! Преобразование идёт от выделения (или всего файла); маркер комментария — по расширению
//! (`//`, `#`, `--`, `<!-- -->`), нет маркера — нет и пункта меню.

use std::path::Path;

/// Маркер комментария: строчный или парный.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comment {
    /// Маркер в начале строки: `//`, `#`, `--`.
    Line(&'static str),
    /// Парный маркер: `<!--` … `-->`.
    Block(&'static str, &'static str),
}

impl Comment {
    /// Как маркер пишется в меню и в подсказке.
    pub fn label(self) -> &'static str {
        match self {
            Comment::Line(token) => token,
            Comment::Block(open, _) => open,
        }
    }
}

/// Маркер комментария по расширению файла. `None` — про этот вид файла мы ничего не знаем: тогда
/// `Ctrl+/` честно говорит `no-comment`, а не ставит чужой маркер.
pub fn comment_for(path: &Path) -> Option<Comment> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        // Семейство C: и то, что на него похоже.
        "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "java" | "kt" | "kts" | "js" | "mjs"
        | "cjs" | "ts" | "tsx" | "jsx" | "go" | "swift" | "scala" | "dart" | "php" | "zsh"
        | "bash" => Comment::Line("//"),
        "css" | "scss" | "less" => Comment::Block("/*", "*/"),
        "py" | "pyi" | "rb" | "sh" | "toml" | "yaml" | "yml" | "conf" | "cfg" | "ini" | "mk"
        | "make" | "ps1" | "r" | "pl" | "nim" => Comment::Line("#"),
        "sql" | "lua" | "hs" | "ada" => Comment::Line("--"),
        "html" | "htm" | "xml" | "svg" | "md" | "markdown" => Comment::Block("<!--", "-->"),
        "bat" | "cmd" => Comment::Line("REM"),
        _ => return None,
    })
}

/// Что сделать с текстом. Идентификаторы — провода протокола и подписи меню.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    Upper,
    Lower,
    Title,
    Sort,
    SortUnique,
    UniqueAdjacent,
    TrimTrailing,
    RemoveEmpty,
    Comment,
    CommentAdd,
    Uncomment,
    JsonFormat,
    JsonMinify,
}

/// Все преобразования в том порядке, в каком они стоят в меню «Текст».
pub const ALL: &[Transform] = &[
    Transform::Upper,
    Transform::Lower,
    Transform::Title,
    Transform::Sort,
    Transform::SortUnique,
    Transform::UniqueAdjacent,
    Transform::TrimTrailing,
    Transform::RemoveEmpty,
    Transform::Comment,
    Transform::CommentAdd,
    Transform::Uncomment,
    Transform::JsonFormat,
    Transform::JsonMinify,
];

impl Transform {
    /// Идентификатор для протокола (`edit transform upper`).
    pub fn id(self) -> &'static str {
        match self {
            Transform::Upper => "upper",
            Transform::Lower => "lower",
            Transform::Title => "title",
            Transform::Sort => "sort",
            Transform::SortUnique => "sort-unique",
            Transform::UniqueAdjacent => "unique-adjacent",
            Transform::TrimTrailing => "trim-trailing",
            Transform::RemoveEmpty => "remove-empty",
            Transform::Comment => "comment",
            Transform::CommentAdd => "comment-add",
            Transform::Uncomment => "uncomment",
            Transform::JsonFormat => "json-format",
            Transform::JsonMinify => "json-minify",
        }
    }

    /// Подпись для меню окна.
    pub fn label(self) -> &'static str {
        match self {
            Transform::Upper => "Верхний регистр",
            Transform::Lower => "Нижний регистр",
            Transform::Title => "Каждое слово с заглавной",
            Transform::Sort => "Сортировать строки",
            Transform::SortUnique => "Сортировать и убрать дубли",
            Transform::UniqueAdjacent => "Убрать соседние дубли",
            Transform::TrimTrailing => "Обрезать пробелы в конце строк",
            Transform::RemoveEmpty => "Убрать пустые строки",
            Transform::Comment => "Комментарий",
            Transform::CommentAdd => "Закомментировать",
            Transform::Uncomment => "Раскомментировать",
            Transform::JsonFormat => "JSON: форматировать",
            Transform::JsonMinify => "JSON: сжать",
        }
    }

    pub fn parse(id: &str) -> Option<Transform> {
        ALL.iter().copied().find(|item| item.id() == id)
    }

    /// Применить к тексту. `None` — менять нечего (или это не наш текст).
    ///
    /// `comment` нужен только `Comment`; остальные преобразования его не смотрят.
    pub fn apply(self, text: &str, comment: Option<Comment>) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        let changed = match self {
            // Регистр — по строкам: `to_uppercase` меняет длину строки (ẞ), и
            // считать позиции после него бессмысленно, поэтому работаем текстом.
            Transform::Upper => Some(text.to_uppercase()),
            Transform::Lower => Some(text.to_lowercase()),
            Transform::Title => Some(title_case(text)),
            Transform::Sort => Some(sorted(text, false)),
            Transform::SortUnique => Some(sorted(text, true)),
            Transform::UniqueAdjacent => Some(unique_adjacent(text)),
            Transform::TrimTrailing => Some(trim_trailing(text)),
            Transform::RemoveEmpty => Some(remove_empty(text)),
            Transform::Comment => comment.and_then(|comment| toggle_comment(text, comment)),
            Transform::CommentAdd => comment.and_then(|comment| set_comment(text, comment, true)),
            Transform::Uncomment => comment.and_then(|comment| set_comment(text, comment, false)),
            Transform::JsonFormat => json(text, true),
            Transform::JsonMinify => json(text, false),
        }?;
        if changed == text { None } else { Some(changed) }
    }
}

/// Каждое слово с заглавной, остальное — как было.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            if at_word_start {
                out.extend(ch.to_uppercase());
            } else {
                out.push(ch);
            }
            at_word_start = false;
        } else {
            out.push(ch);
            // Разделитель — граница слова, кроме кавычек и скобок: после них
            // слово продолжается (`don't`, `(x)`), а после пробела и дефиса — нет.
            at_word_start =
                ch.is_whitespace() || ch == '-' || ch == '/' || ch == '_' || ch == '.';
        }
    }
    out
}

/// Сортировка строк (без последнего перевода строки в хвосте).
fn sorted(text: &str, unique: bool) -> String {
    let tail = text.ends_with('\n');
    let mut lines: Vec<&str> = text.split('\n').collect();
    if tail {
        lines.pop();
    }
    lines.sort_unstable_by_key(|line| line.to_lowercase());
    if unique {
        lines.dedup();
    }
    let mut out = lines.join("\n");
    if tail {
        out.push('\n');
    }
    out
}

/// Убрать повторы, стоящие подряд.
fn unique_adjacent(text: &str) -> String {
    let tail = text.ends_with('\n');
    let mut lines: Vec<&str> = text.split('\n').collect();
    if tail {
        lines.pop();
    }
    lines.dedup();
    let mut out = lines.join("\n");
    if tail {
        out.push('\n');
    }
    out
}

fn trim_trailing(text: &str) -> String {
    text.split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

fn remove_empty(text: &str) -> String {
    let tail = text.ends_with('\n');
    let lines: Vec<&str> = text
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect();
    let mut out = lines.join("\n");
    if tail && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Комментарий: если все непустые строки уже с маркером — снять, иначе поставить. Отступ не
/// съедается: маркер встаёт **после** пробелов, поэтому вложенность не ломается, а снятие
/// возвращает строку ровно такой, какой она была.
/// Закомментировать или раскомментировать строки: переключатель (`toggle_comment`)
/// выбирает направление по строкам, а явный вызов (`set_comment`) делает одно из двух.
fn toggle_comment(text: &str, comment: Comment) -> Option<String> {
    let tail = text.ends_with('\n');
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if tail {
        lines.pop();
    }
    let (open, close) = match comment {
        Comment::Line(token) => (token, token),
        Comment::Block(open, close) => (open, close),
    };
    let filled: Vec<&String> = lines.iter().filter(|line| !line.trim().is_empty()).collect();
    if filled.is_empty() {
        return None;
    }
    let all_commented = filled.iter().all(|line| {
        let body = line.trim_start();
        body.starts_with(open) && (!close.is_empty())
    });
    apply_comment_lines(&mut lines, comment, !all_commented);
    let mut out = lines.join("\n");
    if tail {
        out.push('\n');
    }
    Some(out)
}

fn set_comment(text: &str, comment: Comment, add: bool) -> Option<String> {
    let tail = text.ends_with('\n');
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if tail {
        lines.pop();
    }
    if !lines.iter().any(|line| !line.trim().is_empty()) {
        return None;
    }
    apply_comment_lines(&mut lines, comment, add);
    let mut out = lines.join("\n");
    if tail {
        out.push('\n');
    }
    Some(out)
}

fn apply_comment_lines(lines: &mut [String], comment: Comment, add: bool) {
    let (open, close) = match comment {
        Comment::Line(token) => (token, token),
        Comment::Block(open, close) => (open, close),
    };
    if !add {
        for line in lines {
            let indent = line.len() - line.trim_start().len();
            let body = line.trim_start().to_string();
            let Some(mut rest) = body.strip_prefix(open).map(str::to_string) else {
                continue;
            };
            // Хвост снимаем только у парного маркера: у строчного `//` в конце
            // строки — это уже чужой комментарий, а не наш.
            if matches!(comment, Comment::Block(..))
                && let Some(stripped) = rest.strip_suffix(close)
            {
                rest = stripped.to_string();
            }
            // Пробелы вокруг маркера — наши, их и убираем: `// текст` → `текст`.
            let mut rest = rest.strip_prefix(' ').unwrap_or(&rest).to_string();
            if matches!(comment, Comment::Block(..)) {
                rest = rest.trim_end().to_string();
            }
            let mut rebuilt = String::new();
            rebuilt.push_str(&line[..indent]);
            rebuilt.push_str(&rest);
            *line = rebuilt;
        }
    } else {
        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            let body = line[indent..].to_string();
            let block = matches!(comment, Comment::Block(..));
            let mut rebuilt = String::new();
            rebuilt.push_str(&line[..indent]);
            rebuilt.push_str(open);
            rebuilt.push(' ');
            rebuilt.push_str(&body);
            if block {
                rebuilt.push(' ');
                rebuilt.push_str(close);
            }
            *line = rebuilt;
        }
    }
}

/// JSON: `pretty` — с отступами, иначе — в одну строку. Не разбирается — `None`.
fn json(text: &str, pretty: bool) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let out = if pretty {
        serde_json::to_string_pretty(&value).ok()?
    } else {
        serde_json::to_string(&value).ok()?
    };
    let mut out = out;
    if text.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_transforms_follow_the_selection() {
        assert_eq!(Transform::Upper.apply("привет мир", None).as_deref(), Some("ПРИВЕТ МИР"));
        assert_eq!(Transform::Lower.apply("ПРИВЕТ", None).as_deref(), Some("привет"));
        assert_eq!(
            Transform::Title.apply("привет мир-два", None).as_deref(),
            Some("Привет Мир-Два")
        );
        // Уже так — менять нечего, и это не ошибка: правка просто не пишется.
        assert_eq!(Transform::Upper.apply("ПРИВЕТ", None), None);
    }

    #[test]
    fn sorting_keeps_the_trailing_newline_and_ignores_case() {
        assert_eq!(
            Transform::Sort.apply("б\nА\nв\n", None).as_deref(),
            Some("А\nб\nв\n")
        );
        assert_eq!(
            Transform::SortUnique.apply("b\na\nb\n", None).as_deref(),
            Some("a\nb\n")
        );
        assert_eq!(
            Transform::UniqueAdjacent.apply("a\na\nb\na\n", None).as_deref(),
            Some("a\nb\na\n")
        );
    }

    #[test]
    fn whitespace_transforms_touch_only_what_they_name() {
        assert_eq!(
            Transform::TrimTrailing.apply("one   \n two \n", None).as_deref(),
            Some("one\n two\n")
        );
        assert_eq!(
            Transform::RemoveEmpty.apply("one\n\n  \ntwo\n", None).as_deref(),
            Some("one\ntwo\n")
        );
    }

    #[test]
    fn comment_marker_goes_after_the_indent_and_comes_back() {
        let rust = comment_for(Path::new("a.rs"));
        assert_eq!(rust, Some(Comment::Line("//")));
        assert_eq!(
            Transform::Comment.apply("    let x = 1;", rust).as_deref(),
            Some("    // let x = 1;")
        );
        assert_eq!(
            Transform::Comment
                .apply("    // let x = 1;", rust)
                .as_deref(),
            Some("    let x = 1;")
        );
        // Все строки уже закомментированы — снимаем со всех.
        assert_eq!(
            Transform::Comment.apply("// a\n// b", rust).as_deref(),
            Some("a\nb")
        );
        // Часть — ставим на все.
        assert_eq!(
            Transform::Comment.apply("// a\nb", rust).as_deref(),
            Some("// // a\n// b")
        );
        // Неизвестное расширение — честный отказ, а не чужой маркер.
        assert_eq!(comment_for(Path::new("data.bin")), None);
        assert_eq!(Transform::Comment.apply("x", None), None);
    }

    #[test]
    fn block_comments_close_themselves() {
        let html = comment_for(Path::new("page.html"));
        assert_eq!(html, Some(Comment::Block("<!--", "-->")));
        assert_eq!(
            Transform::Comment.apply("<p>x</p>", html).as_deref(),
            Some("<!-- <p>x</p> -->")
        );
        assert_eq!(
            Transform::Comment.apply("<!-- <p>x</p> -->", html).as_deref(),
            Some("<p>x</p>")
        );
    }

    #[test]
    fn json_goes_both_ways_and_refuses_garbage() {
        let pretty = Transform::JsonFormat.apply(r#"{"a":1,"b":[2]}"#, None).expect("формат");
        assert!(pretty.contains("\n  \"a\": 1"), "{pretty}");
        let minified = Transform::JsonMinify.apply(&pretty, None).expect("сжатие");
        assert_eq!(minified, r#"{"a":1,"b":[2]}"#);
        assert_eq!(Transform::JsonFormat.apply("не json", None), None);
    }

    #[test]
    fn every_transform_has_a_unique_id() {
        let mut ids: Vec<&str> = ALL.iter().map(|item| item.id()).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "идентификаторы преобразований повторяются");
        for item in ALL {
            assert_eq!(Transform::parse(item.id()), Some(*item));
        }
    }
}
