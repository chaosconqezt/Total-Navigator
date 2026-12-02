//! Встроенные справки окна: шпаргалка по Markdown и клавиши окон.
//! Справка — **документ**, а не отдельный экран: её показывает то же окно `F3`, поэтому работают поиск,
//! переход к строке, оглавление (`Ctrl+J`) и прокрутка. С диска ничего не читается: строки собираются
//! из тех же данных, что меню (`MD_MARKS`, `winmenu`), так шпаргалка не разъезжается с панелью и меню.
//! Клавиши окон собирает оболочка (`Shell::keys_sheet`): подписи зависят от состояния окна.

use crate::markdown::MD_MARKS;

/// Какая справка открыта в окне просмотра.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    /// Что и как писать в Markdown: всё, что умеют панель и меню.
    Markdown,
    /// Клавиши окна правки и окна просмотра — по разделам меню.
    Keys,
}

/// Все справки — в порядке показа в ошибках и меню.
pub const SHEETS: &[Sheet] = &[Sheet::Markdown, Sheet::Keys];

impl Sheet {
    /// Идентификатор для протокола (`view help markdown`).
    pub fn id(self) -> &'static str {
        match self {
            Sheet::Markdown => "markdown",
            Sheet::Keys => "keys",
        }
    }

    /// Заголовок окна и пункта меню.
    pub fn title(self) -> &'static str {
        match self {
            Sheet::Markdown => "Шпаргалка по Markdown",
            Sheet::Keys => "Клавиши окон",
        }
    }

    pub fn parse(id: &str) -> Option<Sheet> {
        SHEETS.iter().copied().find(|sheet| sheet.id() == id)
    }
}

/// Шпаргалка по Markdown — документ разметки. Список маркеров берётся из `MD_MARKS`: порядок и подписи
/// те же, что на панели инструментов и в меню «Markdown» правки; образцы — из `MdMark::sample`.
pub fn markdown_sheet() -> Vec<String> {
    let mut lines: Vec<String> = vec![
        "# Шпаргалка по Markdown".to_string(),
        String::new(),
        "Правка (`F4`) вставляет маркеры с панели и из меню «Markdown», просмотр (`F3`)"
            .to_string(),
        "показывает тот же файл разметкой, а `Ctrl+Shift+M` возвращает исходник.".to_string(),
        "Разбирается не всё: HTML и вложенные блоки остаются текстом.".to_string(),
        String::new(),
        "## Маркеры".to_string(),
        String::new(),
    ];
    for mark in MD_MARKS {
        lines.push(format!("- {}: {}", mark.title(), mark.sample()));
    }
    lines.extend(
        [
            String::new(),
            "## Блок кода".to_string(),
            String::new(),
            "Три обратные кавычки с двух сторон; язык пишется сразу после открывающих."
                .to_string(),
            String::new(),
            "```".to_string(),
            "fn main() {}".to_string(),
            "```".to_string(),
            String::new(),
            "## Таблица".to_string(),
            String::new(),
            "Шапка, строка из дефисов, потом строки тела:".to_string(),
            String::new(),
            "| Что | Как писать |".to_string(),
            "| --- | --- |".to_string(),
            "| строка | столбцы через черту |".to_string(),
            String::new(),
            "## Мелочи".to_string(),
            String::new(),
            "- Пустая строка разделяет абзацы, заголовок и список.".to_string(),
            "- Пункт списка начинается с `-`, нумерованный — с цифры и точки.".to_string(),
            "- Оглавление документа — `Ctrl+J` в просмотре.".to_string(),
            "- Всё, чего у нас нет, помечено в меню значком `✗`.".to_string(),
        ],
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{MarkdownKind, outline, parse};

    #[test]
    fn sheets_have_an_id_a_title_and_reverse_parsing() {
        for sheet in SHEETS {
            assert!(!sheet.id().is_empty());
            assert!(!sheet.title().is_empty());
            assert_eq!(Sheet::parse(sheet.id()), Some(*sheet));
        }
        assert_eq!(Sheet::parse("нет-такой"), None);
    }

    #[test]
    fn the_markdown_sheet_is_a_document_with_every_mark() {
        let sheet = markdown_sheet();
        assert_eq!(sheet[0], "# Шпаргалка по Markdown");
        let parsed = parse(&sheet);
        assert_eq!(parsed.len(), sheet.len(), "номер строки — по документу");
        // Каждый маркер панели назван в шпаргалке хотя бы раз.
        let text = sheet.join("\n");
        for mark in MD_MARKS {
            assert!(
                text.contains(mark.title()),
                "в шпаргалке нет маркера «{}»",
                mark.title()
            );
        }
    }

    #[test]
    fn the_sheet_has_an_outline_and_a_real_code_block() {
        let sheet = markdown_sheet();
        let headings = outline(&sheet);
        assert!(headings.len() >= 4, "шпаргалка без разделов");
        assert_eq!(headings[0].text, "Шпаргалка по Markdown");
        // Блок кода в шпаргалке — настоящий: ограда и строка внутри неё.
        let parsed = parse(&sheet);
        let code_lines = parsed
            .iter()
            .filter(|line| line.kind == MarkdownKind::Code)
            .count();
        assert!(code_lines >= 2, "блок кода в шпаргалке не разобрался");
    }

    #[test]
    fn the_sheet_says_what_it_does_not_do() {
        let text = markdown_sheet().join("\n");
        assert!(text.contains("HTML"), "шпаргалка молчит о том, чего нет");
        assert!(text.contains('✗'));
    }
}
