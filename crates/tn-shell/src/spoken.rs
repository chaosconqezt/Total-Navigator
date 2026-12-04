//! Что диктор произносит про состояние окна (`FM-59`, дыра 5).
//!
//! **Зачем это здесь, а не во вьюхе.** Роль и имя для диктора — часть поведения, а не
//! оформления: их нельзя «нарисовать красивее», их можно только соврать. Поэтому текст
//! живёт в модели, рядом с курсором и отметками, и проверяется тестами без GPU. Вьюха
//! берёт готовую строку и отдаёт её платформе — сама ничего не придумывает.
//!
//! **Что именно обещано.** Диктор говорит: где стоит курсор, что за элемент, отмечен ли
//! он, сколько отмечено и почему строка скрыта. Он **не** говорит размер и дату: их
//! человек слышит отдельным запросом, иначе переход по списку превращается в чтение
//! таблицы вслух.
//!
//! **Чего здесь нет и почему.** Самих ролей платформы (`accessibility_node`,
//! `Role::ListRow`) здесь нет: у `gpui` их ставит вьюха, и проверить, что macOS и Windows
//! действительно отдают их диктору, можно только на живой машине с включённым
//! Narrator/VoiceOver. Пока этого не сделал человек, `SMOKE.md` §2б держит пункт
//! «диктор» открытым, а карточка `FM-59` — дыру 5 частично закрытой: **текст доказан
//! тестом, разметка — нет**.

use tn_core::entry::{EntryKind, FileEntry};

/// Что нужно знать диктору про одну строку списка.
///
/// Числа — не текст: `size` остаётся `u64`, а форматирует его тот, кто говорит, чтобы
/// модель не решала, «КБ» это или «килобайт».
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpokenRow {
    /// Имя так, как его видит человек (у `..` — «на уровень выше»).
    pub name: String,
    /// Каталог это, файл или выход наверх.
    pub kind: EntryKind,
    /// Курсор стоит на этой строке.
    pub cursor: bool,
    /// Строка отмечена (`Ins`).
    pub marked: bool,
    /// Скрыта точкой в начале имени.
    pub hidden: bool,
    /// Размер файла в байтах; у каталогов и `..` — ноль.
    pub size: u64,
    /// Сколько байт у файла с конца: диктор говорит «усечён» только когда это правда.
    pub truncated: bool,
}

/// Описание строки панели словами — то, что услышит человек.
///
/// Порядок слов намеренно один и тот же на всех строках: «имя, тип, состояние». Диктор
/// читает строку за строкой, и если порядок скачет, слушать невозможно.
pub fn row(row: &SpokenRow) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("«{}»", row.name));
    parts.push(
        match row.kind {
            EntryKind::Parent => "на уровень выше".to_string(),
            EntryKind::Dir => "каталог".to_string(),
            EntryKind::File => "файл".to_string(),
        },
    );
    if row.cursor {
        parts.push("курсор".to_string());
    }
    if row.marked {
        parts.push("отмечен".to_string());
    }
    if row.hidden {
        parts.push("скрытый".to_string());
    }
    if row.truncated {
        parts.push("усечён".to_string());
    }
    parts.join(", ")
}

/// Описание целой панели: куда она смотрит и сколько отмечено.
///
/// Отдельно от строки, потому что диктор сообщает это при входе в панель и при смене
/// каталога — а не после каждой стрелки.
pub fn panel(path: &str, rows: usize, marked: usize) -> String {
    let shown = match rows {
        1 => "1 строка".to_string(),
        _ => format!("{rows} строк"),
    };
    match marked {
        0 => format!("Панель «{path}»: {shown}, ничего не отмечено"),
        1 => format!("Панель «{path}»: {shown}, отмечен 1 элемент"),
        _ => format!("Панель «{path}»: {shown}, отмечено {marked} элементов"),
    }
}

/// Описание диалога: заголовок, вопрос и кнопка, которую нажмёт `Enter`.
///
/// `default` — подпись главной кнопки (`Choice::label`), `None` — главной нет и `Enter`
/// не подтверждает ничего: про это диктор обязан сказать вслух, иначе человек нажмёт и
/// не поймёт, что произошло.
pub fn dialog(title: &str, prompt: &str, default: Option<&str>) -> String {
    let mut text = format!("Диалог «{title}».");
    if !prompt.trim().is_empty() {
        text.push(' ');
        text.push_str(prompt.trim());
        if !text.ends_with(['.', '!', '?']) {
            text.push('.');
        }
    }
    match default {
        Some(label) => text.push_str(&format!(" Главная кнопка: «{label}».")),
        None => text.push_str(" Главной кнопки нет: Enter ничего не подтверждает."),
    }
    text
}

/// Строка списка по элементу и состоянию панели.
pub fn row_of(entry: &FileEntry, cursor: bool, marked: bool, truncated: bool) -> SpokenRow {
    SpokenRow {
        name: match entry.kind() {
            EntryKind::Parent => "на уровень выше".to_string(),
            _ => entry.display().to_string(),
        },
        kind: entry.kind(),
        cursor,
        marked,
        // Ветку `..` в скрытые не записываем: `FileEntry` уже знает, что скрыто,
        // а его правило (`display.starts_with('.')` и не «.»/«..») — единственное.
        hidden: entry.is_hidden(),
        // У каталога байтов нет: «4096 байт» — это размер записи, а не содержимого.
        size: if entry.kind() == EntryKind::File {
            entry.size()
        } else {
            0
        },
        truncated,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(kind: EntryKind, name: &str, size: u64) -> FileEntry {
        FileEntry::new(PathBuf::from(name), kind, size, None, None)
    }

    #[test]
    fn a_row_says_name_kind_and_state_in_one_order() {
        let file = row(&SpokenRow {
            name: "a.txt".to_string(),
            kind: EntryKind::File,
            cursor: true,
            marked: true,
            hidden: false,
            size: 12,
            truncated: false,
        });
        assert_eq!(file, "«a.txt», файл, курсор, отмечен");

        // Ни размера, ни даты: их человек спрашивает отдельно, иначе список
        // превращается в чтение таблицы вслух.
        assert!(!file.contains("12"));
    }

    #[test]
    fn a_hidden_file_says_it_is_hidden_and_a_parent_is_not_a_hidden_dotdot() {
        let hidden = row_of(&entry(EntryKind::File, ".bashrc", 5), false, false, false);
        assert!(hidden.hidden, "точка в начале — скрытый");
        assert!(row(&hidden).contains("скрытый"));

        // `..` начинается с точки, но скрытым не бывает: это выход наверх.
        let up = row_of(&FileEntry::parent_row(std::path::Path::new("/tmp")), false, false, false);
        assert!(!up.hidden, "«..» — не скрытый файл");
        assert_eq!(up.name, "на уровень выше");
        assert!(!up.truncated);
    }

    #[test]
    fn a_directory_has_no_size_but_a_file_keeps_it() {
        let dir = row_of(&entry(EntryKind::Dir, "src", 4096), false, false, false);
        assert_eq!(dir.size, 0, "у каталога байтов нет");
        let file = row_of(&entry(EntryKind::File, "a.bin", 4096), false, false, false);
        assert_eq!(file.size, 4096, "у файла размер настоящий");
    }

    #[test]
    fn a_panel_counts_change_in_number_and_wording() {
        assert_eq!(
            panel("C:/temp", 5, 0),
            "Панель «C:/temp»: 5 строк, ничего не отмечено"
        );
        assert_eq!(
            panel("C:/temp", 5, 1),
            "Панель «C:/temp»: 5 строк, отмечен 1 элемент"
        );
        assert_eq!(
            panel("C:/temp", 5, 3),
            "Панель «C:/temp»: 5 строк, отмечено 3 элементов"
        );
        // Одна строка — не «1 строк», иначе диктор читает «одна строк».
        assert_eq!(
            panel("C:/temp", 1, 0),
            "Панель «C:/temp»: 1 строка, ничего не отмечено"
        );
    }

    #[test]
    fn a_dialog_names_its_default_and_says_when_there_is_none() {
        assert_eq!(
            dialog("Удалить файл?", "Переместить в корзину: a.txt", Some("Да")),
            "Диалог «Удалить файл?». Переместить в корзину: a.txt. Главная кнопка: «Да»."
        );
        // Опасный вопрос без главной кнопки: `Enter` не подтверждает ничего — и
        // диктор обязан это сказать, иначе человек нажмёт и не поймёт результата.
        assert_eq!(
            dialog("Перечитать с диска?", "", None),
            "Диалог «Перечитать с диска?». Главной кнопки нет: Enter ничего не подтверждает."
        );
    }
}

// ---- Дверь для протокола и диктора ------------------------------------------

/// Что произнести про состояние оболочки: `row`, `panel` или `dialog`.
///
/// Одна дверь на три вопроса, потому что диктор задаёт их в одном месте: сначала
/// «куда я смотрю», потом «на чём стою», потом «что меня спрашивают». `None` — нечего
/// говорить; протокол отвечает `error: nothing-to-say`, а не пустой строкой.
pub fn say(shell: &crate::Shell, what: &str) -> Option<String> {
    match what {
        "row" => {
            let pane = shell.pane(shell.active());
            let index = pane.cursor();
            let entry = pane.rows().get(index)?;
            // Отметка спрашивается по номеру строки: путь у `..` — каталог, а не элемент.
            let marked = pane.is_marked_row(index);
            let cursor = true;
            Some(row(&row_of(entry, cursor, marked, false)))
        }
        "panel" => {
            let side = shell.active();
            let pane = shell.pane(side);
            let path = pane.location().display().to_string();
            let rows = pane.rows().len();
            let marked = pane.marked_count();
            Some(panel(&path, rows, marked))
        }
        "dialog" => {
            let active_dialog = shell.dialog()?;
            // Главная кнопка — та, которую нажмёт `Enter`, а не первая в списке.
            let default = active_dialog.selected_choice().map(|choice| choice.title());
            Some(dialog(
                &active_dialog.title,
                &active_dialog.prompt,
                default,
            ))
        }
        _ => None,
    }
}
