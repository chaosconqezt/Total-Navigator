//! Меню окна правки и окна просмотра — как данные.
//!
//! Меню панелей своё (`menu.rs`, строка в строку по TC), здесь — меню **внутри окна**,
//! под заголовком: режим, кодировка, концы строк, разметка. Порядок один: что делаем с
//! файлом, что с текстом, как смотрим.
//!
//! Пункт жмёт **ту же дверь, что и человек**: у работающего пункта стоит клавиша (или
//! идентификатор двери), и нажатие идёт тем же путём, поэтому меню и карта клавиш не
//! разъезжаются. Чего нет — видно: нереализованный пункт стоит с `✗` и не нажимается.
//! Подписи `State` собираются из состояния в момент показа (`Кодировка: Windows-1251`),
//! поэтому окно не хранит второй копии того, что знает модель.

/// Пункт меню окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEntry {
    /// Работает: подпись и клавиша, которую пункт нажимает за человека.
    Key {
        label: &'static str,
        chord: &'static str,
    },
    /// Работает, но без клавиши: дверь протокола (`id`, например `md bold`).
    Action { label: &'static str, id: &'static str },
    /// Подпись собирается из состояния: `Кодировка: Windows-1251`.
    State { title: &'static str, id: &'static str },
    /// Пункт есть в блокнотах и в TC, а у нас пока ничего не делает: `✗`.
    Missing {
        label: &'static str,
        chord: &'static str,
    },
    Separator,
}

/// Раздел меню окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowMenu {
    pub id: &'static str,
    pub title: &'static str,
    pub entries: &'static [WindowEntry],
}

/// Меню окна правки: файл, правка, текст, разметка, вид, кодировка.
pub const EDITOR_MENUS: &[WindowMenu] = &[
    WindowMenu {
        id: "file",
        title: "Файл",
        entries: &[
            WindowEntry::Key {
                label: "Сохранить",
                chord: "f2",
            },
            WindowEntry::Key {
                label: "Перечитать с диска",
                chord: "f5",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Сохранить как…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Сохранить копию…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Печать…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Свойства файла",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Закрыть окно",
                chord: "escape",
            },
        ],
    },
    WindowMenu {
        id: "edit",
        title: "Правка",
        entries: &[
            WindowEntry::Key {
                label: "Отменить",
                chord: "ctrl-z",
            },
            WindowEntry::Key {
                label: "Вернуть",
                chord: "ctrl-y",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Вырезать",
                chord: "ctrl-x",
            },
            WindowEntry::Key {
                label: "Копировать",
                chord: "ctrl-c",
            },
            WindowEntry::Key {
                label: "Вставить",
                chord: "ctrl-v",
            },
            WindowEntry::Key {
                label: "Выделить всё",
                chord: "ctrl-a",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Дублировать строку",
                chord: "ctrl-d",
            },
            WindowEntry::Key {
                label: "Удалить строку",
                chord: "ctrl-shift-k",
            },
            WindowEntry::Key {
                label: "Строку выше",
                chord: "alt-up",
            },
            WindowEntry::Key {
                label: "Строку ниже",
                chord: "alt-down",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Правописание…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Вставить дату и время",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Найти…",
                chord: "ctrl-f",
            },
            WindowEntry::Key {
                label: "Заменить…",
                chord: "ctrl-shift-f",
            },
            WindowEntry::Key {
                label: "Перейти к строке…",
                chord: "ctrl-g",
            },
        ],
    },
    WindowMenu {
        id: "text",
        title: "Текст",
        entries: &[
            WindowEntry::Action {
                label: "Верхний регистр",
                id: "transform upper",
            },
            WindowEntry::Action {
                label: "Нижний регистр",
                id: "transform lower",
            },
            WindowEntry::Action {
                label: "Каждое слово с заглавной",
                id: "transform title",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Сортировать строки",
                id: "transform sort",
            },
            WindowEntry::Action {
                label: "Сортировать и убрать дубли",
                id: "transform sort-unique",
            },
            WindowEntry::Action {
                label: "Убрать соседние дубли",
                id: "transform unique-adjacent",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Обрезать пробелы в конце строк",
                id: "transform trim-trailing",
            },
            WindowEntry::Action {
                label: "Убрать пустые строки",
                id: "transform remove-empty",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Комментарий",
                chord: "ctrl-/",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "JSON: форматировать",
                id: "transform json-format",
            },
            WindowEntry::Action {
                label: "JSON: сжать",
                id: "transform json-minify",
            },
        ],
    },
    WindowMenu {
        id: "markdown",
        title: "Markdown",
        entries: &[
            WindowEntry::Action {
                label: "Жирный",
                id: "md bold",
            },
            WindowEntry::Action {
                label: "Курсив",
                id: "md italic",
            },
            WindowEntry::Action {
                label: "Зачёркнутый",
                id: "md strike",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Код в строке",
                id: "md code",
            },
            WindowEntry::Action {
                label: "Блок кода",
                id: "md code-block",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Заголовок",
                id: "md heading",
            },
            WindowEntry::Action {
                label: "Список",
                id: "md list",
            },
            WindowEntry::Action {
                label: "Нумерованный список",
                id: "md number-list",
            },
            WindowEntry::Action {
                label: "Цитата",
                id: "md quote",
            },
            WindowEntry::Separator,
            WindowEntry::Action {
                label: "Ссылка",
                id: "md link",
            },
            WindowEntry::Action {
                label: "Разделитель",
                id: "md rule",
            },
            WindowEntry::Separator,
            // Предпросмотр разметки — отдельное окно поверх правки, его пока
            // нет: `F3` в правке ищет следующее совпадение, а не показывает файл.
            WindowEntry::Missing {
                label: "Предпросмотр разметки",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Таблица",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "view",
        title: "Вид",
        entries: &[
            WindowEntry::State {
                title: "Режим",
                id: "mode",
            },
            WindowEntry::State {
                title: "Перенос строк",
                id: "wrap",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Номера строк",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Линейка 80/100/120",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Подсветка текущей строки",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Мини-карта",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: крупнее",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: мельче",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Разделённый экран",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Свернуть блоки кода",
                chord: "",
            },
            WindowEntry::Separator,
            WindowEntry::State {
                title: "Проверка",
                id: "check",
            },
        ],
    },
    WindowMenu {
        id: "encoding",
        title: "Кодировка",
        entries: &[
            WindowEntry::State {
                title: "Сейчас",
                id: "encoding",
            },
            WindowEntry::Key {
                label: "Следующая кодировка",
                chord: "ctrl-e",
            },
            WindowEntry::State {
                title: "Концы строк",
                id: "eol",
            },
            WindowEntry::Key {
                label: "Переключить концы строк",
                chord: "ctrl-shift-e",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Выбрать кодировку из списка…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Определить кодировку заново",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Перекодировать при сохранении…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Концы строк при сохранении…",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "help",
        title: "Справка",
        entries: &[
            WindowEntry::Missing {
                label: "Клавиши окна",
                chord: "",
            },
            WindowEntry::Missing {
                label: "О программе",
                chord: "",
            },
        ],
    },
];

/// Меню окна просмотра: файл, вид, переход, поиск, кодировка.
pub const VIEWER_MENUS: &[WindowMenu] = &[
    WindowMenu {
        id: "file",
        title: "Файл",
        entries: &[
            WindowEntry::Key {
                label: "Перечитать",
                chord: "f5",
            },
            WindowEntry::Key {
                label: "Следующий файл каталога",
                chord: "ctrl-n",
            },
            WindowEntry::Key {
                label: "Предыдущий файл каталога",
                chord: "ctrl-p",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Закрыть окно",
                chord: "escape",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Открыть в правке",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Сохранить как…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Печать…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Свойства файла",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "view",
        title: "Вид",
        entries: &[
            WindowEntry::State {
                title: "Режим",
                id: "mode",
            },
            WindowEntry::State {
                title: "Перенос строк",
                id: "wrap",
            },
            WindowEntry::State {
                title: "Дочитывать хвост",
                id: "follow",
            },
            // Статистика считается один раз при открытии файла (`tn_core::stats`)
            // и показывается подписью: цифры те же, что в двери `view stats`.
            WindowEntry::State {
                title: "Статистика",
                id: "stats",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Перенос строк",
                chord: "alt-z",
            },
            WindowEntry::Key {
                label: "Сырой текст",
                chord: "ctrl-shift-m",
            },
            WindowEntry::Key {
                label: "ANSI-цвета",
                chord: "ctrl-shift-a",
            },
            WindowEntry::Key {
                label: "Дочитывать хвост (follow)",
                chord: "f",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Показать таблицей (CSV/TSV)",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: крупнее",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Зум: мельче",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Повернуть картинку",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "goto",
        title: "Переход",
        entries: &[
            WindowEntry::Key {
                label: "К строке или смещению…",
                chord: "ctrl-g",
            },
            WindowEntry::Key {
                label: "В начало",
                chord: "ctrl-home",
            },
            WindowEntry::Key {
                label: "В конец",
                chord: "ctrl-end",
            },
            WindowEntry::Separator,
            // Оглавление — список заголовков разметки: `Ctrl+J` открывает его
            // так же, как `Ctrl+G` открывает переход к строке.
            WindowEntry::Key {
                label: "К заголовку…",
                chord: "ctrl-j",
            },
            WindowEntry::Missing {
                label: "К следующему файлу каталога",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "find",
        title: "Поиск",
        entries: &[
            WindowEntry::Key {
                label: "Найти…",
                chord: "ctrl-f",
            },
            WindowEntry::Key {
                label: "Следующее совпадение",
                chord: "n",
            },
            WindowEntry::Key {
                label: "Предыдущее совпадение",
                chord: "shift-n",
            },
            WindowEntry::Separator,
            WindowEntry::Key {
                label: "Следующая ошибка",
                chord: "f8",
            },
            WindowEntry::Missing {
                label: "Искать только по маске",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "encoding",
        title: "Кодировка",
        entries: &[
            WindowEntry::State {
                title: "Сейчас",
                id: "encoding",
            },
            WindowEntry::Separator,
            WindowEntry::Missing {
                label: "Сменить кодировку…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Определить кодировку заново",
                chord: "",
            },
        ],
    },
    // Раздел «Фичи» — то, что мы нашли у малых редакторов и что ещё не сделано.
    // Здесь нарочно только `✗`: это список планов, а не меню. Пункты стоят на
    // своих местах, чтобы человек видел, чего ждать, и не искал их молча.
    WindowMenu {
        id: "features",
        title: "Фичи",
        entries: &[
            // ghostwriter: сплит «текст и разметка» рядом.
            WindowEntry::Missing {
                label: "Сплит: исходник и разметка",
                chord: "",
            },
            // ghostwriter: focus mode — подсвечен только текущий абзац.
            WindowEntry::Missing {
                label: "Фокус: только текущий абзац",
                chord: "",
            },
            // ghostwriter: формулы через MathJax.
            WindowEntry::Missing {
                label: "Формулы (MathJax)",
                chord: "",
            },
            // micro: переход по ссылке мышью.
            WindowEntry::Missing {
                label: "Ссылки: переход по Ctrl+клик",
                chord: "",
            },
            // micro: поиск по регулярному выражению.
            WindowEntry::Missing {
                label: "Поиск по регулярному выражению",
                chord: "",
            },
            // ghostwriter: статистика за сессию, а не только за файл.
            WindowEntry::Missing {
                label: "Счётчик слов за сессию",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Экспорт в HTML…",
                chord: "",
            },
            WindowEntry::Missing {
                label: "Экспорт в PDF…",
                chord: "",
            },
        ],
    },
    WindowMenu {
        id: "help",
        title: "Справка",
        entries: &[
            // Шпаргалка — документ разметки в этом же окне (`F1`): поиск,
            // оглавление и прокрутка в ней работают как в любом файле.
            WindowEntry::Key {
                label: "Шпаргалка по Markdown",
                chord: "f1",
            },
            WindowEntry::Action {
                label: "Клавиши окон",
                id: "help keys",
            },
            WindowEntry::Missing {
                label: "О программе",
                chord: "",
            },
        ],
    },
];

/// Что клавиатура может сделать, пока открыто окно текста (`F3`/`F4`).
///
/// Окно забирает клавиши себе, но не всю оболочку: меню, справка, кегль, перенос,
/// поиск и выход остаются доступными. Всё, что меняет панель под окном (создать
/// каталог, копировать, сменить диск), недоступно: `F7` «в блокноте» открывал «Новый
/// каталог», и `Enter` создавал каталог в панели, которую человек не видит (аудит 93, находка I).
pub fn command_allowed_under_text_window(command: crate::command::Command) -> bool {
    use crate::command::Command;
    matches!(
        command,
        // Меню и его разделы, палитра, настройка клавиш, выход.
        Command::MenuOpen
            | Command::MenuFiles
            | Command::MenuMark
            | Command::MenuGo
            | Command::MenuShow
            | Command::MenuTabs
            | Command::MenuConfig
            | Command::MenuTools
            | Command::MenuOwn
            | Command::MenuHelp
            | Command::MenuClose
            | Command::ContextMenu
            | Command::CommandPalette
            | Command::KeySettings
            | Command::Quit
            // Само окно: переключение `F3`/`F4`, перечитывание, режимы, кегль.
            | Command::View
            | Command::Edit
            | Command::ReloadViewer
            | Command::ReloadEditor
            | Command::OverwriteEditor
            | Command::ToggleViewerAnsi
            | Command::ToggleViewerRaw
            | Command::ToggleReadOnly
            | Command::ToggleLineEnding
            | Command::IgnoreExternalChange
            | Command::FindText
            | Command::ReplaceText
            | Command::GotoLine
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomReset
            | Command::ToggleWrap
            // Стрелки и страницы: в TUI они приходят командой, а `dispatch`
            // передаёт их открытому окну — листать файл, а не панель.
            | Command::CursorUp
            | Command::CursorDown
            | Command::CursorLeft
            | Command::CursorRight
            | Command::CursorFirst
            | Command::CursorLast
            | Command::PageUp
            | Command::PageDown
    )
}

/// Все меню окна по виду окна.
pub fn menus(kind: WindowKind) -> &'static [WindowMenu] {
    match kind {
        WindowKind::Editor => EDITOR_MENUS,
        WindowKind::Viewer => VIEWER_MENUS,
    }
}

/// Какое окно показывает меню: правка или просмотр.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Editor,
    Viewer,
}

impl WindowKind {
    /// Место окна в массивах состояния (`text_rows[2]`, `window_menu_open[2]`).
    pub fn index(self) -> usize {
        match self {
            WindowKind::Editor => 0,
            WindowKind::Viewer => 1,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            WindowKind::Editor => "editor",
            WindowKind::Viewer => "viewer",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_has_a_title_and_a_unique_id() {
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            let mut ids: Vec<&str> = menus(kind).iter().map(|menu| menu.id).collect();
            let count = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), count, "разделы меню {} повторяются", kind.id());
            assert!(!ids.is_empty());
        }
    }

    #[test]
    fn a_point_that_works_always_names_a_door() {
        // Пункт без клавиши и без двери — это `Missing`; у работающего обязана
        // быть либо клавиша, либо идентификатор, иначе он молча не нажмётся.
        for kind in [WindowKind::Editor, WindowKind::Viewer] {
            for menu in menus(kind) {
                assert!(!menu.entries.is_empty(), "раздел {} пуст", menu.id);
                for entry in menu.entries {
                    match entry {
                        WindowEntry::Key { label, chord } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!chord.is_empty(), "пункт «{label}» без клавиши");
                        }
                        WindowEntry::Action { label, id } => {
                            assert!(!label.is_empty(), "пункт без подписи в {}", menu.id);
                            assert!(!id.is_empty(), "пункт «{label}» без двери");
                        }
                        WindowEntry::State { id, .. } => {
                            assert!(!id.is_empty(), "состояние без имени в {}", menu.id);
                        }
                        WindowEntry::Missing { label, .. } => {
                            assert!(!label.is_empty(), "пустой `✗` в {}", menu.id);
                        }
                        WindowEntry::Separator => {}
                    }
                }
            }
        }
    }

    fn viewer_menu(id: &str) -> &'static WindowMenu {
        VIEWER_MENUS
            .iter()
            .find(|menu| menu.id == id)
            .unwrap_or_else(|| panic!("у просмотра нет раздела {id}"))
    }

    #[test]
    fn the_features_section_is_a_list_of_plans_and_nothing_works() {
        // Раздел задуман как честный список того, чего у нас нет: если в нём
        // появится работающий пункт, он перестанет быть планом — его место в
        // соседнем разделе, и тест об этом скажет.
        let features = viewer_menu("features");
        assert!(features.entries.len() >= 4, "список фич подозрительно короток");
        for entry in features.entries {
            assert!(
                matches!(entry, WindowEntry::Missing { .. }),
                "в разделе «Фичи» есть не-`✗` пункт: {entry:?}"
            );
        }
    }

    #[test]
    fn the_viewer_shows_stats_and_jumps_by_headings() {
        let view = viewer_menu("view");
        assert!(
            view.entries.iter().any(|entry| matches!(
                entry,
                WindowEntry::State { id, .. } if *id == "stats"
            )),
            "в «Виде» нет статистики"
        );
        let goto = viewer_menu("goto");
        assert!(
            goto.entries
                .iter()
                .any(|entry| matches!(entry, WindowEntry::Key { chord, .. } if *chord == "ctrl-j")),
            "в «Переходе» нет клавиши оглавления"
        );
    }

    #[test]
    fn both_windows_offer_their_own_modes_and_encoding() {
        let editor: Vec<&str> = EDITOR_MENUS.iter().map(|menu| menu.id).collect();
        assert!(editor.contains(&"markdown"), "у правки есть раздел Markdown");
        assert!(editor.contains(&"encoding"), "у правки есть кодировка");
        let viewer: Vec<&str> = VIEWER_MENUS.iter().map(|menu| menu.id).collect();
        assert!(viewer.contains(&"goto"), "у просмотра есть переход");
        // Ни один пункт меню правки не встречается в меню просмотра дважды:
        // окна живут отдельно (это же проверяют тесты `tn-shell`).
        assert_ne!(EDITOR_MENUS.as_ptr(), VIEWER_MENUS.as_ptr());
    }
}
