//! Меню, палитра и нижняя строка — как данные (`INVARIANTS.md` I14, `KEYS.md` §7).
//!
//! Здесь нет ни подписей клавиш, ни решений вьюхи: только структура и текст пунктов.
//! Клавиша всегда приходит из эффективной карты (`keys::primary_label`), поэтому после
//! переназначения меню и подсказки меняются сами, без правки таблиц.

use crate::command::Command;
use crate::keys::KeyMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    /// Работающий пункт: команда есть и исполняется.
    Item(Command),
    /// Команда зарегистрирована, но исполнение появится позже (`FS-SAFETY`/план вех).
    Pending(Command),
    /// Пункт плана: команды ещё нет, клавиша — литерал из `KEYS.md`.
    Placeholder(&'static str, &'static str),
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSection {
    pub id: &'static str,
    pub title: &'static str,
    pub entries: &'static [MenuEntry],
}

/// Порядок разделов повторяет привычку TC: файлы, отметки, вид, переход, инструменты, план.
pub const SECTIONS: &[MenuSection] = &[
    MenuSection {
        id: "files",
        title: "Файлы",
        entries: &[
            // Просмотр работает (`tn-shell::open_view`); правки пока нет — её
            // строка остаётся помеченной, чтобы меню не обещало лишнего.
            MenuEntry::Item(Command::View),
            MenuEntry::Pending(Command::Edit),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Copy),
            MenuEntry::Item(Command::Move),
            MenuEntry::Item(Command::CreateDir),
            MenuEntry::Item(Command::Delete),
            MenuEntry::Item(Command::DeletePermanent),
            MenuEntry::Item(Command::CreateFile),
            MenuEntry::Item(Command::Rename),
            MenuEntry::Separator,
            MenuEntry::Pending(Command::Properties),
            MenuEntry::Item(Command::Refresh),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ClipboardCopy),
            MenuEntry::Item(Command::ClipboardCut),
            MenuEntry::Item(Command::Paste),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Undo),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Quit),
        ],
    },
    MenuSection {
        id: "mark",
        title: "Выделение",
        entries: &[
            MenuEntry::Item(Command::ToggleMark),
            MenuEntry::Item(Command::MarkUpExtend),
            MenuEntry::Item(Command::MarkDownExtend),
            MenuEntry::Item(Command::MarkMask),
            MenuEntry::Item(Command::UnmarkMask),
            MenuEntry::Item(Command::InvertMarks),
            MenuEntry::Separator,
            MenuEntry::Item(Command::MarkAll),
            MenuEntry::Item(Command::ClearMarks),
            MenuEntry::Item(Command::MarkSameExtension),
            MenuEntry::Item(Command::UnmarkSameExtension),
        ],
    },
    MenuSection {
        id: "show",
        title: "Вид",
        entries: &[
            MenuEntry::Item(Command::SortByName),
            MenuEntry::Item(Command::SortByType),
            MenuEntry::Item(Command::SortByModified),
            MenuEntry::Item(Command::SortBySize),
            MenuEntry::Item(Command::SortUnsorted),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ToggleHidden),
            MenuEntry::Item(Command::FocusFilter),
            MenuEntry::Item(Command::ClearFilter),
        ],
    },
    MenuSection {
        id: "go",
        title: "Переход",
        entries: &[
            MenuEntry::Item(Command::Activate),
            MenuEntry::Item(Command::Leave),
            MenuEntry::Item(Command::HistoryBack),
            MenuEntry::Item(Command::HistoryForward),
            MenuEntry::Item(Command::GoToRoot),
            MenuEntry::Item(Command::GoToOtherPane),
            MenuEntry::Separator,
            MenuEntry::Item(Command::SwapPanes),
            MenuEntry::Item(Command::NewTab),
            MenuEntry::Item(Command::CloseTab),
            MenuEntry::Item(Command::ReopenTab),
            MenuEntry::Item(Command::CloseAllTabs),
            MenuEntry::Item(Command::NextTab),
            MenuEntry::Item(Command::PrevTab),
        ],
    },
    MenuSection {
        id: "tools",
        title: "Инструменты",
        entries: &[
            MenuEntry::Item(Command::CommandPalette),
            MenuEntry::Item(Command::KeySettings),
            MenuEntry::Item(Command::DirSize),
            MenuEntry::Item(Command::CleanParts),
        ],
    },
    MenuSection {
        id: "plan",
        title: "План",
        entries: &[
            MenuEntry::Placeholder("Поиск файлов", "Alt+F7"),
            MenuEntry::Placeholder("Ветка (все подкаталоги)", "Ctrl+B"),
            MenuEntry::Placeholder("Архивы", "Alt+F5"),
            MenuEntry::Placeholder("Дерево каталогов", "Ctrl+F8"),
            MenuEntry::Placeholder("Просмотрщик и редактор отдельными программами", "F3/F4"),
        ],
    },
];

/// Команды, которым меню не место, и почему. Пусто в меню — не забыто, а решено.
pub const NOT_IN_MENU: &[(&str, &str)] = &[
    ("cursor_up", "курсор: клавиши без пункта меню (I14, KEYS §4)"),
    ("cursor_down", "курсор: клавиши без пункта меню"),
    ("cursor_left", "курсор: клавиши без пункта меню"),
    ("cursor_right", "курсор: клавиши без пункта меню"),
    ("cursor_first", "курсор: клавиши без пункта меню"),
    ("cursor_last", "курсор: клавиши без пункта меню"),
    ("page_up", "курсор: клавиши без пункта меню"),
    ("page_down", "курсор: клавиши без пункта меню"),
    ("switch_pane", "Tab переключает панель, это не пункт меню"),
    ("menu_open", "F9 открывает меню, пункт в меню ему не нужен"),
    (
        "context_menu",
        "Shift+F10 открывает меню на элементе под курсором",
    ),
    ("menu_close", "F10 и Escape закрывают меню"),
];

/// Разделы, которые имеет смысл показать на элементе под курсором
/// (`Shift+F10`). Действия над файлом, отметки и вид — то, что в TC даёт
/// контекстное меню; переходы и план оттуда не нужны.
pub const CONTEXT_SECTIONS: &[&str] = &["files", "mark", "show"];

/// Индексы `SECTIONS` для контекстного меню — в порядке `SECTIONS`, чтобы
/// навигация влево-вправо не зависела от порядка этого списка.
pub fn context_indices() -> Vec<usize> {
    SECTIONS
        .iter()
        .enumerate()
        .filter(|(_, section)| CONTEXT_SECTIONS.contains(&section.id))
        .map(|(index, _)| index)
        .collect()
}

/// Нижняя строка: функции клавиш, как в TC. Порядок — порядок привычки, не алфавит.
pub const BOTTOM_BAR: &[Command] = &[
    Command::View,
    Command::Edit,
    Command::Copy,
    Command::Move,
    Command::CreateDir,
    Command::Delete,
    Command::CommandPalette,
];

/// Название пункта меню для команды. Текст живёт здесь, а не в вьюхе.
pub fn title(command: Command) -> &'static str {
    match command {
        Command::View => "Просмотр",
        Command::Edit => "Правка",
        Command::Copy => "Копировать",
        Command::Move => "Перенести",
        Command::Delete => "Удалить",
        Command::DeletePermanent => "Удалить окончательно",
        Command::CreateDir => "Новый каталог",
        Command::CreateFile => "Новый файл",
        Command::Rename => "Переименовать",
        Command::Properties => "Свойства",
        Command::Refresh => "Перечитать",
        Command::ClipboardCopy => "Копировать в буфер",
        Command::ClipboardCut => "Вырезать в буфер",
        Command::Paste => "Вставить",
        Command::Quit => "Выход",
        Command::ToggleMark => "Отметить / снять",
        Command::MarkMask => "Отметить по маске",
        Command::UnmarkMask => "Снять по маске",
        Command::InvertMarks => "Инвертировать",
        Command::MarkAll => "Отметить всё",
        Command::ClearMarks => "Снять все",
        Command::MarkSameExtension => "Отметить с тем же расширением",
        Command::UnmarkSameExtension => "Снять с тем же расширением",
        Command::SortByName => "Сортировка по имени",
        Command::SortByType => "Сортировка по типу",
        Command::SortByModified => "Сортировка по дате",
        Command::SortBySize => "Сортировка по размеру",
        Command::SortUnsorted => "Без сортировки",
        Command::ToggleHidden => "Скрытые файлы",
        Command::FocusFilter => "Быстрый фильтр",
        Command::ClearFilter => "Снять фильтр",
        Command::Activate => "Открыть",
        Command::Leave => "Вверх",
        Command::HistoryBack => "Назад",
        Command::HistoryForward => "Вперёд",
        Command::GoToRoot => "В корень",
        Command::GoToOtherPane => "В каталог другой панели",
        Command::SwapPanes => "Обменять панели",
        Command::NewTab => "Новая вкладка",
        Command::CloseTab => "Закрыть вкладку",
        Command::CloseAllTabs => "Закрыть все вкладки",
        Command::NextTab => "Следующая вкладка",
        Command::PrevTab => "Предыдущая вкладка",
        Command::ReopenTab => "Вернуть закрытую вкладку",
        Command::SwitchPane => "Другая панель",
        Command::CommandPalette => "Палитра команд",
        Command::KeySettings => "Настройка клавиш",
        Command::CleanParts => "Убрать остатки операций",
        Command::Undo => "Отменить",
        Command::DirSize => "Посчитать размер",
        Command::MarkUpExtend => "Отметить вверх",
        Command::MarkDownExtend => "Отметить вниз",
        Command::MenuOpen => "Меню",
        Command::ContextMenu => "Контекстное меню",
        Command::MenuClose => "Закрыть меню",
        Command::CursorUp => "Курсор вверх",
        Command::CursorDown => "Курсор вниз",
        Command::CursorLeft => "Курсор влево",
        Command::CursorRight => "Курсор вправо",
        Command::CursorFirst => "В начало",
        Command::CursorLast => "В конец",
        Command::PageUp => "Страница вверх",
        Command::PageDown => "Страница вниз",
    }
}

/// Один шаг палитры: команда, её название и основная клавиша из карты.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    pub command: Command,
    pub title: &'static str,
    pub key: Option<String>,
}

/// Палитра — тот же реестр, а не второй список (`INVARIANTS.md` I6).
/// Фильтр — подстрока без учёта регистра по названию и по `id`.
pub fn palette(keymap: &KeyMap, query: &str) -> Vec<PaletteItem> {
    let needle = query.trim().to_lowercase();
    Command::ALL
        .iter()
        .copied()
        .filter(|command| {
            needle.is_empty()
                || title(*command).to_lowercase().contains(&needle)
                || command.id().contains(&needle)
        })
        .map(|command| PaletteItem {
            command,
            title: title(command),
            key: keymap.primary_label(command),
        })
        .collect()
}

/// Строка меню вместе с тем, что о ней надо знать вьюхе.
///
/// Номер выбранного пункта (`MenuState::item`) считается по **пунктам**, а строка
/// в меню — по **строкам**: между ними заголовок, разделители и заглушки плана.
/// Пока это различие не было выражено данными, окно подсвечивало не тот пункт:
/// при `item = 0` жирным становился заголовок, а «Просмотр» оставался как обычный.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuLine {
    pub text: String,
    /// Пункт под выбором: сюда придёт `Enter`.
    pub selected: bool,
    /// Заголовок раздела (`== Файлы ==`): в выпадающем меню окна он не нужен.
    pub header: bool,
    /// По этой строке нельзя «встать»: разделитель или заглушка плана.
    pub selectable: bool,
}

/// Строки меню для текстового экрана: клавиша резолвится из карты, литералов нет.
pub fn render(keymap: &KeyMap, section: usize) -> Vec<String> {
    render_view(keymap, section, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

/// То же, но с выбором: `selected_item` — номер пункта, как в `MenuState::item`.
pub fn render_view(keymap: &KeyMap, section: usize, selected_item: usize) -> Vec<MenuLine> {
    let mut lines = Vec::new();
    let Some(section_ref) = SECTIONS.get(section) else {
        return lines;
    };
    lines.push(MenuLine {
        text: format!("== {} ==", section_ref.title),
        selected: false,
        header: true,
        selectable: false,
    });
    let mut item = 0;
    for entry in section_ref.entries {
        let line = match entry {
            MenuEntry::Item(command) => {
                let line = MenuLine {
                    text: line_for(keymap, *command, ""),
                    selected: item == selected_item,
                    header: false,
                    selectable: true,
                };
                item += 1;
                line
            }
            MenuEntry::Pending(command) => {
                let line = MenuLine {
                    text: line_for(keymap, *command, "  (не реализовано)"),
                    selected: item == selected_item,
                    header: false,
                    selectable: true,
                };
                item += 1;
                line
            }
            MenuEntry::Placeholder(text, key) => MenuLine {
                text: format!("  {text}  ({key})  план"),
                selected: false,
                header: false,
                selectable: false,
            },
            MenuEntry::Separator => MenuLine {
                text: "  ---".to_string(),
                selected: false,
                header: false,
                selectable: false,
            },
        };
        lines.push(line);
    }
    lines
}


fn line_for(keymap: &KeyMap, command: Command, suffix: &str) -> String {
    match keymap.primary_label(command) {
        Some(key) => format!("  {:<34}{key}{suffix}", title(command)),
        None => format!("  {}{suffix}", title(command)),
    }
}

/// Нижняя строка: клавиша из карты плюс название (`F5 Копировать`).
///
/// В строке только то, что работает. Раньше здесь стояли `F3 Просмотр` и
/// `F4 Правка`, а меню честно помечало их «не реализовано» — две подписи про
/// одно и то же говорили разное. Дописывать пометку в строку нельзя: она
/// растягивается на всю ширину окна и начинает переноситься, съедая панели,
/// поэтому недоделанное просто не попадает в подсказку. В меню и в справке по
/// клавишам пункт остаётся с пометкой.
pub fn bottom_bar(keymap: &KeyMap) -> Vec<String> {
    BOTTOM_BAR
        .iter()
        .filter(|command| !is_pending(**command))
        .map(|command| match keymap.primary_label(*command) {
            Some(key) => format!("{key} {}", title(*command)),
            None => title(*command).to_string(),
        })
        .collect()
}

/// Команды нижней строки — для тестов и справки.
pub fn bottom_bar_commands() -> &'static [Command] {
    BOTTOM_BAR
}

/// Команда показана в меню как недоделанная (`MenuEntry::Pending`).
pub fn is_pending(command: Command) -> bool {
    SECTIONS.iter().any(|section| {
        section
            .entries
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Pending(c) if *c == command))
    })
}

/// Все команды, которые меню показывает (работающие и запланированные).
pub fn menu_commands() -> Vec<Command> {
    let mut out = Vec::new();
    for section in SECTIONS {
        for entry in section.entries {
            match entry {
                MenuEntry::Item(command) | MenuEntry::Pending(command) => out.push(*command),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_command_is_either_in_the_menu_or_explained() {
        let mut seen: HashSet<Command> = HashSet::new();
        for command in menu_commands() {
            assert!(seen.insert(command), "{command:?} стоит в меню дважды (I14)");
        }
        let mut explained = 0;
        for (id, reason) in NOT_IN_MENU {
            let command = Command::from_id(id).unwrap_or_else(|| panic!("нет команды {id}"));
            assert!(!reason.is_empty(), "у {id} нет причины отсутствия в меню");
            assert!(!seen.contains(&command), "{id} и в меню, и в списке причин");
            explained += 1;
        }
        let missing: Vec<&str> = Command::ALL
            .iter()
            .filter(|command| !seen.contains(command))
            .map(|command| command.id())
            .filter(|id| !NOT_IN_MENU.iter().any(|(known, _)| known == id))
            .collect();
        assert!(missing.is_empty(), "команды без места в меню и без причины: {missing:?}");
        assert_eq!(seen.len() + explained, Command::ALL.len());
    }

    #[test]
    fn every_section_has_a_working_item_and_the_plan_has_none() {
        for section in SECTIONS {
            let live = section
                .entries
                .iter()
                .filter(|entry| matches!(entry, MenuEntry::Item(_)))
                .count();
            if section.id == "plan" {
                assert_eq!(live, 0, "в «План» не должно быть рабочих пунктов (I14)");
                assert!(
                    section
                        .entries
                        .iter()
                        .all(|entry| matches!(entry, MenuEntry::Placeholder(..))),
                    "в «План» только пункты плана"
                );
            } else {
                assert!(live > 0, "раздел «{}» из одних заглушек", section.title);
            }
        }
        // TC-разделы не прячут рабочие команды в «План».
        let plan_commands = menu_commands()
            .into_iter()
            .filter(|command| {
                SECTIONS
                    .iter()
                    .find(|section| section.id == "plan")
                    .map(|plan| {
                        plan.entries.iter().any(|entry| {
                            matches!(entry, MenuEntry::Item(c) | MenuEntry::Pending(c) if c == command)
                        })
                    })
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(plan_commands, 0);
    }

    #[test]
    fn the_menu_marks_what_is_not_done_and_only_that() {
        // Меню не обещает того, чего нет. Просмотр теперь работает
        // (`tn-shell::open_view`), правка — ещё нет, и её строка помечена.
        let entries = || SECTIONS.iter().flat_map(|section| section.entries);
        assert!(
            entries().any(|entry| matches!(entry, MenuEntry::Item(Command::View))),
            "просмотр — рабочий пункт, а не заглушка"
        );
        assert!(
            entries().any(|entry| matches!(entry, MenuEntry::Pending(Command::Edit))),
            "правка ещё не сделана — строка обязана быть помечена"
        );

        let map = KeyMap::default_map();
        let files = render(&map, 0);
        assert!(
            files
                .iter()
                .any(|line| line.contains("Просмотр") && !line.contains("не реализовано")),
            "просмотр без пометки: {files:?}"
        );
        assert!(
            files
                .iter()
                .any(|line| line.contains("Правка") && line.contains("не реализовано")),
            "правка с пометкой: {files:?}"
        );
    }

    #[test]
    fn the_selected_item_is_the_item_not_the_line() {
        // Живой скриншот: меню открывалось, `Enter` бил по «Просмотр», а подсветки
        // не было видно. Причина — сравнение номера пункта с номером строки:
        // между ними заголовок раздела и разделители.
        let map = KeyMap::default_map();

        // `item = 0` — «Просмотр» (первый пункт раздела, третья строка).
        let view = render_view(&map, 0, 0);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(selected.len(), 1, "выбран ровно один пункт: {view:?}");
        assert!(selected[0].contains("Просмотр"), "{selected:?}");

        // Второй пункт — «Правка»: тоже `(не реализовано)`, но в меню он есть.
        let view = render_view(&map, 0, 1);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert!(selected[0].contains("Правка"), "{selected:?}");
        assert!(!view[0].selected, "заголовок не выбирается: {:?}", view[0]);

        // `item = 2` — «Копировать»: он идёт после «Просмотра», «Правки» и разделителя.
        let view = render_view(&map, 0, 2);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(selected.len(), 1, "{view:?}");
        assert!(selected[0].contains("Копировать"), "{selected:?}");

        // Заглушки плана и разделители невыбираемы, номера пунктов их не считают.
        let plan = SECTIONS.iter().position(|section| section.id == "plan").unwrap();
        let view = render_view(&map, plan, 0);
        assert!(view.iter().filter(|line| line.selected).count() <= 1);
        assert!(view.iter().all(|line| line.header || !line.selectable));

        // Текст меню один и тот же, с выбором и без него.
        let plain: Vec<String> = render(&map, 0);
        let viewed: Vec<String> = render_view(&map, 0, usize::MAX)
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(plain, viewed);
    }

    #[test]
    fn the_bottom_bar_promises_only_what_works() {
        // Внизу окна обещание: `F3 Просмотр` и `F4 Правка` там стояли как рабочие,
        // хотя меню помечает их «не реализовано». Теперь подсказка — только готовое.
        let map = KeyMap::default_map();
        let bar = bottom_bar(&map);
        assert!(!is_pending(Command::View), "просмотр теперь работает");
        assert!(is_pending(Command::Edit), "правки ещё нет");
        assert!(!is_pending(Command::Copy), "копирование работает");
        assert!(
            bar.iter().any(|line| line.contains("Просмотр") && line.contains("F3")),
            "работающий просмотр в подсказке есть: {bar:?}"
        );
        assert!(
            !bar.iter().any(|line| line.contains("Правка")),
            "нижняя строка не обещает правку: {bar:?}"
        );
        assert_eq!(bar.len(), BOTTOM_BAR.len() - 1, "{bar:?}");
        // Каждая подпись — про работающий пункт.
        assert!(bar.iter().all(|line| !line.contains("не реализовано")));
    }

    #[test]
    fn bottom_bar_shows_keys_from_the_map_not_literals() {
        let map = KeyMap::default_map();
        let bar = bottom_bar(&map);
        assert_eq!(bar.len(), BOTTOM_BAR.len() - 1, "одна подсказка — про недоделанное");
        assert_eq!(bar[0], "F3 Просмотр", "подпись берётся из карты");
        assert_eq!(bar[1], "F5 Копировать", "подпись берётся из карты");
        let mut seen: HashSet<Command> = HashSet::new();
        for command in BOTTOM_BAR {
            assert!(seen.insert(*command), "нижняя строка повторяет {command:?}");
            assert!(
                map.primary_label(*command).is_some(),
                "у {command:?} нет клавиши — подпись была бы пустой"
            );
        }
    }

    #[test]
    fn palette_finds_commands_by_title_and_id() {
        let map = KeyMap::default_map();
        let found = palette(&map, "копир");
        assert!(
            found.iter().any(|item| item.command == Command::Copy),
            "по названию: {found:?}"
        );
        let by_id = palette(&map, "toggle_mark");
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].command, Command::ToggleMark);
        assert_eq!(by_id[0].key.as_deref(), Some("Insert"));
        assert_eq!(palette(&map, "").len(), Command::ALL.len(), "пустой запрос — весь реестр");
    }
}
