//! HTML без показа тегов (Lister, «Вид → HTML», клавиша `5`): файл читается как текст, теги
//! убираются, мнемоники разворачиваются, блочные теги дают перевод строки, содержимое `<script>`
//! и `<style>` выбрасывается целиком. Это не парсер: DOM не строится, всё, что не похоже на тег,
//! остаётся как есть. Зачем: прочитать текст страницы, не открывая браузер, и найти в нём слово
//! обычным `Ctrl+F`.

/// Текст без тегов, по строкам. Пробелы в конце строк срезаются, подряд идущие пустые строки
/// схлопываются до одной: HTML с тегом на каждой строке иначе давал бы по пустой строке на
/// каждый `<div>`. Пустой результат — пустой вектор (просмотр скажет «файл пуст»).
pub fn to_text(text: &str) -> Vec<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = tag_end(&rest[start..]) else {
            // Нет закрывающего `>` — дальше не тег, а текст: оставляем как есть.
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let tag = &rest[start + 1..start + end];
        let name = tag_name(tag);
        let normalized_name = name.to_ascii_lowercase();
        let closing = tag.trim_start().starts_with('/');
        rest = &rest[start + end + 1..];
        if !closing && matches!(normalized_name.as_str(), "script" | "style") {
            // Содержимое выбрасывается до закрывающего тега; сам он снимется на следующем шаге.
            let close = format!("</{normalized_name}");
            rest = match rest.to_ascii_lowercase().find(&close) {
                Some(at) => &rest[at..],
                None => "",
            };
        }
        // Два блочных тега подряд (`</h1><p>`) дают один перевод строки, а не пустую строку.
        if is_block(name) && !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(rest);
    collapse_lines(&decode_entities(&out))
}

/// Где заканчивается тег: индекс закрывающего `>` от начала `s` (оно начинается с `<`).
/// `>` внутри кавычек тега его не закрывает (`<a title="a>b">`), комментарий `<!-- … -->`
/// заканчивается на `-->`. `None` — тег не закрыт.
fn tag_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let comment = bytes.starts_with(b"<!--");
    let mut quote = 0u8;
    for (index, &byte) in bytes.iter().enumerate().skip(1) {
        if comment {
            if byte == b'>' && index >= 3 && bytes[index - 2..=index] == *b"-->" {
                return Some(index);
            }
            continue;
        }
        match byte {
            b'"' | b'\'' if quote == 0 => quote = byte,
            b'"' | b'\'' if quote == byte => quote = 0,
            b'>' if quote == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

/// Имя тега маленькими буквами (`</P class="x">` → `p`); у комментария — пустое.
fn tag_name(tag: &str) -> &str {
    let tag = tag.trim_start().trim_start_matches('/');
    let end = tag
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .unwrap_or(tag.len());
    &tag[..end]
}

/// Теги, вокруг которых в тексте начинается новая строка.
fn is_block(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "p"
            | "div"
            | "br"
            | "li"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "table"
            | "tr"
            | "td"
            | "th"
            | "thead"
            | "tbody"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "hr"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "nav"
            | "aside"
            | "figure"
            | "figcaption"
            | "address"
            | "details"
            | "summary"
            | "form"
            | "option"
            | "title"
            | "head"
            | "body"
            | "html"
            | "script"
            | "style"
    )
}

/// Именованные мнемоники, которые встречаются в тексте чаще прочих; остальные (редкие) остаются
/// как написаны — врать незнакомым знаком хуже, чем показать `&copy;`.
fn entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "ensp" => " ",
        "emsp" => " ",
        "thinsp" => " ",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "laquo" => "«",
        "raquo" => "»",
        "bull" => "•",
        "middot" => "·",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "euro" => "€",
        "ruble" => "₽",
        _ => return None,
    })
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(semi) = after.find(';') else {
            out.push_str(&rest[start..]);
            return out;
        };
        // Мнемоника длиннее десяти знаков — не мнемоника, а текст с амперсандом.
        let name = &after[..semi];
        let replacement = match name.strip_prefix('#') {
            Some(digits) => numeric_entity(digits),
            None => entity(name).map(str::to_string),
        };
        match replacement {
            Some(text) => {
                out.push_str(&text);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn numeric_entity(digits: &str) -> Option<String> {
    let code = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => digits.parse::<u32>().ok()?,
    };
    char::from_u32(code).map(|c| c.to_string())
}

fn collapse_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() && lines.last().is_some_and(String::is_empty) {
            continue;
        }
        lines.push(line.to_string());
    }
    while lines.first().is_some_and(String::is_empty) || lines.last().is_some_and(String::is_empty) {
        if lines.first().is_some_and(String::is_empty) {
            lines.remove(0);
        }
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::to_text;

    #[test]
    fn tags_go_away_entities_come_back_and_blocks_break_lines() {
        let html = "<html><body><h1>Привет &amp; мир</h1><p>Первый<br>второй</p></body></html>";
        assert_eq!(to_text(html), ["Привет & мир", "Первый", "второй"]);
        // `&#1040;` — кириллическая «А», `&#x42;` — латинская «B».
        assert_eq!(to_text("&#1040;&#x42; &lt;b&gt;"), ["АB <b>"]);
        // Тег с `>` в кавычках — один тег, комментарий снимается целиком.
        assert_eq!(to_text("<a title=\"a>b\">x</a><!-- c\n>d --><p>y"), ["x", "y"]);
    }

    #[test]
    fn scripts_and_styles_lose_their_content_and_blank_lines_collapse() {
        let html = "<style>\np { }\n</style>\n<!-- c -->A\n<script>var x = \"<p>\";</script>\nB\n\n\n\nC";
        assert_eq!(to_text(html), ["A", "", "B", "", "C"]);
        assert_eq!(to_text("<p>only<p>tags</p>"), ["only", "tags"]);
        assert!(to_text("<div></div>").is_empty());
        assert_eq!(to_text("a < b"), ["a < b"], "одиночный `<` — текст, а не тег");
        assert_eq!(to_text("<SCRIPT>secret</SCRIPT><P>visible<BR>next</P>"), ["visible", "next"]);
    }
}
