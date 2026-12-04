//! Полоса кнопок окна правки `F4` — как данные (`FM-42` / `F4-18`).
//!
//! Десять групп по образцу человека: Файл, Запись, Соседи, Буфер, История, Поиск,
//! Символы, Комментарий, Вид, Невидимое. Кнопка жмёт ту же дверь или клавишу, что и человек
//! (`Key`, `Action`, `Toggle`); нереализованное честно помечено `Missing` (`✗`).
//! Доступность (`enabled`) и состояние (`checked`) обогащает оболочка (`tn-shell`).

/// Группа кнопок тулбара (между группами — разделитель).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: &'static str,
    pub title: &'static str,
}

/// Действие кнопки тулбара.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// Нажимает клавишу окна правки (`ctrl-n`, `f2`, `ctrl-z`).
    Key { chord: &'static str },
    /// Зовёт дверь окна (`open`, `saveas`, `step-prev`, `transform comment-add`).
    Action { door: &'static str },
    /// Переключатель состояния (`specials`).
    Toggle { id: &'static str },
    /// Пока не реализовано: рисуется серым с `✗`.
    Missing { why: &'static str },
}

/// Описание одной кнопки полосы.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Button {
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    /// Имя иконки из набора темы (`IconName`), без прямой зависимости от `gpui-kit`.
    pub icon: &'static str,
    pub kind: ButtonKind,
}

/// Десять групп полосы окна правки `F4` в порядке образца.
pub const GROUPS: &[Group] = &[
    Group { id: "file", title: "Файл" },
    Group { id: "save", title: "Запись" },
    Group { id: "neighbors", title: "Соседи" },
    Group { id: "clipboard", title: "Буфер" },
    Group { id: "history", title: "История" },
    Group { id: "search", title: "Поиск" },
    Group { id: "symbols", title: "Символы" },
    Group { id: "comment", title: "Комментарий" },
    Group { id: "view", title: "Вид" },
    Group { id: "invisible", title: "Невидимое" },
];

/// Все кнопки тулбара `F4` по порядку групп.
pub const EDITOR_BUTTONS: &[Button] = &[
    // 1. Файл
    Button {
        id: "new",
        group: "file",
        title: "Новый",
        icon: "file-plus",
        kind: ButtonKind::Key { chord: "ctrl-n" },
    },
    Button {
        id: "open",
        group: "file",
        title: "Открыть",
        icon: "folder-open",
        kind: ButtonKind::Action { door: "open" },
    },
    Button {
        id: "reload",
        group: "file",
        title: "Перечитать",
        icon: "refresh",
        kind: ButtonKind::Key { chord: "f5" },
    },
    // 2. Запись
    Button {
        id: "save",
        group: "save",
        title: "Сохранить",
        icon: "save",
        kind: ButtonKind::Key { chord: "f2" },
    },
    Button {
        id: "saveas",
        group: "save",
        title: "Сохранить как…",
        icon: "file-text",
        kind: ButtonKind::Action { door: "saveas" },
    },
    // 3. Соседи
    Button {
        id: "prev",
        group: "neighbors",
        title: "Предыдущий файл",
        icon: "chevron-left",
        kind: ButtonKind::Action { door: "step-prev" },
    },
    Button {
        id: "next",
        group: "neighbors",
        title: "Следующий файл",
        icon: "chevron-right",
        kind: ButtonKind::Action { door: "step-next" },
    },
    // 4. Буфер
    Button {
        id: "cut",
        group: "clipboard",
        title: "Вырезать",
        icon: "scissors",
        kind: ButtonKind::Key { chord: "ctrl-x" },
    },
    Button {
        id: "copy",
        group: "clipboard",
        title: "Копировать",
        icon: "copy",
        kind: ButtonKind::Key { chord: "ctrl-c" },
    },
    Button {
        id: "paste",
        group: "clipboard",
        title: "Вставить",
        icon: "clipboard",
        kind: ButtonKind::Key { chord: "ctrl-v" },
    },
    Button {
        id: "delete",
        group: "clipboard",
        title: "Удалить",
        icon: "trash",
        kind: ButtonKind::Key { chord: "delete" },
    },
    // 5. История
    Button {
        id: "undo",
        group: "history",
        title: "Отменить",
        icon: "undo",
        kind: ButtonKind::Key { chord: "ctrl-z" },
    },
    Button {
        id: "redo",
        group: "history",
        title: "Повторить",
        icon: "redo",
        kind: ButtonKind::Key { chord: "ctrl-y" },
    },
    // 6. Поиск
    Button {
        id: "find",
        group: "search",
        title: "Найти",
        icon: "search",
        kind: ButtonKind::Action { door: "find" },
    },
    Button {
        id: "replace",
        group: "search",
        title: "Заменить",
        icon: "replace",
        kind: ButtonKind::Action { door: "replace" },
    },
    Button {
        id: "find-in-files",
        group: "search",
        title: "Найти в файлах",
        icon: "folder-search",
        kind: ButtonKind::Missing {
            why: "поиск по нескольким файлам",
        },
    },
    // 7. Символы
    Button {
        id: "insert-symbol",
        group: "symbols",
        title: "Вставить символ",
        icon: "type",
        kind: ButtonKind::Missing {
            why: "таблица символов",
        },
    },
    // 8. Комментарий
    Button {
        id: "comment",
        group: "comment",
        title: "Закомментировать",
        icon: "message-square",
        kind: ButtonKind::Action {
            door: "transform comment-add",
        },
    },
    Button {
        id: "uncomment",
        group: "comment",
        title: "Раскомментировать",
        icon: "minus",
        kind: ButtonKind::Action {
            door: "transform uncomment",
        },
    },
    // 9. Вид
    Button {
        id: "font",
        group: "view",
        title: "Шрифт",
        icon: "settings",
        kind: ButtonKind::Missing {
            why: "системный диалог шрифта",
        },
    },
    Button {
        id: "zoom-in",
        group: "view",
        title: "Увеличить",
        icon: "zoom-in",
        kind: ButtonKind::Key { chord: "ctrl-=" },
    },
    Button {
        id: "zoom-out",
        group: "view",
        title: "Уменьшить",
        icon: "zoom-out",
        kind: ButtonKind::Key { chord: "ctrl--" },
    },
    // 10. Невидимое
    Button {
        id: "specials",
        group: "invisible",
        title: "Специальные символы",
        icon: "eye",
        kind: ButtonKind::Toggle { id: "specials" },
    },
];

/// Найти кнопку по её идентификатору.
pub fn find_button(id: &str) -> Option<&'static Button> {
    EDITOR_BUTTONS.iter().find(|button| button.id == id)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn groups_and_button_ids_are_unique_and_ordered() {
        assert_eq!(GROUPS.len(), 10, "ровно 10 групп по образцу");
        let group_ids: HashSet<&str> = GROUPS.iter().map(|group| group.id).collect();
        assert_eq!(group_ids.len(), GROUPS.len());

        let mut button_ids = HashSet::new();
        for button in EDITOR_BUTTONS {
            assert!(
                button_ids.insert(button.id),
                "повторяющийся id кнопки: {}",
                button.id
            );
            assert!(
                group_ids.contains(button.group),
                "неизвестная группа '{}' у кнопки '{}'",
                button.group,
                button.id
            );
        }
        let stubs: Vec<&str> = EDITOR_BUTTONS
            .iter()
            .filter(|button| matches!(button.kind, ButtonKind::Missing { .. }))
            .map(|button| button.id)
            .collect();
        assert_eq!(stubs, vec!["find-in-files", "insert-symbol", "font"]);
    }
}
