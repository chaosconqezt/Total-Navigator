//! Меню, палитра и нижняя строка — как данные (`INVARIANTS.md` I14, `KEYS.md` §7).
//! Ни подписей клавиш, ни решений вьюхи: только структура и текст пунктов. Клавиша всегда
//! приходит из эффективной карты (`keys::primary_label`), поэтому после переназначения меню
//! и подсказки меняются сами, без правки таблиц.

use crate::command::Command;
use crate::keys::KeyMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    /// Работающий пункт: команда есть и исполняется, клавиша — из карты.
    Item(Command),
    /// Пункт без функции в этой версии: подпись и клавиша — литерал из `KEYS.md`.
    /// Показывается с `✗` впереди и **не выбирается**: `Enter` и стрелки его пропускают. Так меню
    /// говорит правду дважды — и что пункт есть в TC, и что у нас он пока ничего не делает.
    Missing(&'static str, &'static str),
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSection {
    pub id: &'static str,
    pub title: &'static str,
    pub entries: &'static [MenuEntry],
}

/// Порядок разделов — как в меню-баре TC по скриншотам пользователя: файлы, выделение,
/// навигация, вид, вкладки, конфигурация, инструменты, «Наше», «Справка». Сети и FTP у нас
/// нет вовсе; «Наше» — наши экраны, «Справка» стоит справа (`RIGHT_SECTIONS`).
pub const SECTIONS: &[MenuSection] = &[
    MenuSection {
        id: "files",
        title: "Файлы",
        // Состав — по скриншоту TC от пользователя (round 50), строка в строку.
        // Пунктов, которых на скрине нет, здесь не бывает: файловые операции
        // (`F5`–`F8`), буфер и отмена живут в отстойнике (`NOT_IN_MENU`).
        entries: &[
            MenuEntry::Item(Command::Activate),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Attributes),
            MenuEntry::Item(Command::Properties),
            MenuEntry::Missing("Комментарий к файлу…", ""),
            MenuEntry::Item(Command::DirSize),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Rename),
            MenuEntry::Missing("Переименовать файл/каталог под курсором…", ""),
            MenuEntry::Item(Command::MassRename),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ContextMenu),
            MenuEntry::Missing("Показать внутреннее контекстное меню", ""),
            MenuEntry::Missing("Внутреннее меню для файла под курсором", ""),
            MenuEntry::Item(Command::CompareByContent),
            MenuEntry::Missing("Сравнить с внутренним инструментом…", ""),
            // На скрине это подменю (стрелка справа); у нас вложенности нет —
            // два его пункта стоят рядом, с клавишами. Отступление — `GAPS.md`.
            MenuEntry::Item(Command::View),
            MenuEntry::Item(Command::Edit),
            MenuEntry::Missing("Печать", ""),
            MenuEntry::Separator,
            MenuEntry::Missing("Упаковать…", "Alt+F5"),
            MenuEntry::Missing("Распаковать…", "Alt+F9"),
            MenuEntry::Missing("Протестировать архив(ы)", "Alt+Shift+F9"),
            MenuEntry::Item(Command::Shortcut),
            MenuEntry::Separator,
            MenuEntry::Item(Command::SplitFile),
            MenuEntry::Item(Command::JoinFiles),
            MenuEntry::Missing("Кодировать (MIME, UUE, XXE)…", ""),
            MenuEntry::Missing("Декодировать (MIME, UUE, XXE, BinHex, yEnc)…", ""),
            MenuEntry::Item(Command::ChecksumsCount),
            MenuEntry::Item(Command::ChecksumsVerify),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Quit),
        ],
    },
    MenuSection {
        id: "mark",
        title: "Выделение",
        // Состав — по скриншоту TC (round 51), строка в строку. Наши семь
        // рабочих пунктов стоят там же, где их родня в TC; остальное — `✗`.
        entries: &[
            MenuEntry::Item(Command::MarkMask),
            MenuEntry::Missing("Выделить группу (файлы/папки)", ""),
            MenuEntry::Item(Command::UnmarkMask),
            MenuEntry::Missing("Снять выделение группы (файлы/папки)", ""),
            MenuEntry::Separator,
            MenuEntry::Item(Command::MarkAll),
            MenuEntry::Item(Command::MarkFiles),
            MenuEntry::Item(Command::ClearMarks),
            MenuEntry::Item(Command::UnmarkFiles),
            MenuEntry::Separator,
            MenuEntry::Item(Command::MarkSameName),
            MenuEntry::Item(Command::MarkSameExtension),
            MenuEntry::Item(Command::MarkSameNameExt),
            MenuEntry::Item(Command::UnmarkSameName),
            MenuEntry::Item(Command::UnmarkSameExtension),
            MenuEntry::Item(Command::UnmarkSameNameExt),
            MenuEntry::Separator,
            MenuEntry::Item(Command::MarkSamePath),
            MenuEntry::Item(Command::UnmarkSamePath),
            MenuEntry::Separator,
            MenuEntry::Item(Command::InvertMarks),
            MenuEntry::Item(Command::InvertFiles),
            MenuEntry::Separator,
            MenuEntry::Item(Command::SaveSelection),
            MenuEntry::Item(Command::RestoreSelection),
            MenuEntry::Item(Command::SaveSelectionFile),
            MenuEntry::Item(Command::SaveSelectionFileAnsi),
            MenuEntry::Item(Command::LoadSelectionFile),
            MenuEntry::Item(Command::LoadSelectionClipboard),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CompareDirs),
            MenuEntry::Item(Command::CompareDirsRecursive),
            MenuEntry::Item(Command::CompareDirsHideSame),
        ],
    },
    MenuSection {
        id: "go",
        title: "Навигация",
        // Состав — по скриншоту TC (round 52), строка в строку.
        entries: &[
            MenuEntry::Item(Command::ActivateLeft),
            MenuEntry::Item(Command::ActivateRight),
            MenuEntry::Separator,
            MenuEntry::Item(Command::HistoryBack),
            MenuEntry::Item(Command::HistoryForward),
            MenuEntry::Separator,
            MenuEntry::Missing("Дерево каталогов…", "Alt+F10"),
            // Открытие каталога под курсором — это `Enter` из «Файлов»; второй
            // пункт той же команды запрещён (I14), поэтому здесь подпись с `✗`.
            MenuEntry::Item(Command::OpenUnderCursor),
            MenuEntry::Item(Command::Leave),
            MenuEntry::Item(Command::GoToRoot),
            MenuEntry::Missing("Перейти в корень заблокированной вкладки", ""),
            MenuEntry::Item(Command::HistoryList),
            MenuEntry::Item(Command::HistoryListAll),
            MenuEntry::Item(Command::Favorites),
            MenuEntry::Separator,
            MenuEntry::Item(Command::DrivesLeft),
            MenuEntry::Item(Command::DrivesRight),
            MenuEntry::Item(Command::NextDrive),
            MenuEntry::Item(Command::PrevDrive),
            MenuEntry::Separator,
            MenuEntry::Item(Command::EditPath),
            MenuEntry::Item(Command::NavChains),
            MenuEntry::Missing("Перейти на панель инструментов", "Alt+Shift+F11"),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CursorFirst),
            MenuEntry::Item(Command::NextMarked),
            MenuEntry::Item(Command::PreviousMarked),
            MenuEntry::Separator,
            MenuEntry::Item(Command::SyncDirs),
            MenuEntry::Item(Command::OpenInLeft),
            MenuEntry::Item(Command::OpenInRight),
            MenuEntry::Item(Command::TargetEqualsSource),
            MenuEntry::Item(Command::SwapPanes),
            MenuEntry::Item(Command::SwapPanesAll),
            MenuEntry::Separator,
            MenuEntry::Item(Command::Refresh),
            MenuEntry::Item(Command::WatchDirs),
        ],
    },
    MenuSection {
        id: "show",
        title: "Вид",
        // Состав — по скриншоту TC (round 53), строка в строку. Рабочих пунктов
        // пять: сортировки; всё остальное — режимы и фильтры, которых у нас нет.
        entries: &[
            MenuEntry::Missing("Расширенные настройки", ""),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ViewBrief),
            MenuEntry::Item(Command::ViewDetailed),
            MenuEntry::Missing("Комментарии", "Ctrl+Shift+F2"),
            MenuEntry::Missing("Пользовательский набор колонок", "Shift+F1"),
            MenuEntry::Missing("Управление наборами колонок", ""),
            MenuEntry::Missing("Пользовательский стиль оформления", ""),
            MenuEntry::Item(Command::ViewThumbnails),
            MenuEntry::Item(Command::DirectoryTree),
            MenuEntry::Missing("Дерево в отдельной панели", "Ctrl+Shift+F8"),
            MenuEntry::Item(Command::DirSizesAll),
            MenuEntry::Item(Command::ThumbsRefresh),
            MenuEntry::Separator,
            MenuEntry::Item(Command::QuickView),
            MenuEntry::Separator,
            MenuEntry::Item(Command::SortByName),
            MenuEntry::Item(Command::SortByType),
            MenuEntry::Item(Command::SortByModified),
            MenuEntry::Item(Command::SortBySize),
            MenuEntry::Item(Command::SortUnsorted),
            MenuEntry::Item(Command::ReverseSort),
            MenuEntry::Separator,
            MenuEntry::Item(Command::FilterAll),
            MenuEntry::Item(Command::FilterPrograms),
            MenuEntry::Item(Command::FilterImages),
            MenuEntry::Item(Command::FilterDialog),
            MenuEntry::Item(Command::FilterMarked),
            MenuEntry::Item(Command::BranchView),
            MenuEntry::Item(Command::BranchSelected),
            MenuEntry::Item(Command::ExcludeList),
            MenuEntry::Separator,
            MenuEntry::Item(Command::PanelsStacked),
            MenuEntry::Item(Command::PanelsEqualSize),
            MenuEntry::Item(Command::HideInactivePane),
        ],
    },
    MenuSection {
        id: "tabs",
        title: "Вкладки",
        // Состав — по скриншоту TC (round 54), строка в строку.
        entries: &[
            MenuEntry::Item(Command::NewTab),
            MenuEntry::Item(Command::NewTabBackground),
            MenuEntry::Separator,
            MenuEntry::Item(Command::LockTab),
            MenuEntry::Item(Command::PartialLockTab),
            MenuEntry::Separator,
            MenuEntry::Item(Command::OpenTabHere),
            MenuEntry::Item(Command::OpenTabHereOther),
            MenuEntry::Separator,
            MenuEntry::Item(Command::NextTab),
            MenuEntry::Item(Command::PrevTab),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CloseTab),
            MenuEntry::Item(Command::CloseAllTabs),
        ],
    },
    MenuSection {
        id: "tools",
        title: "Конфигурация",
        // На скриншоте TC (round 54) в этом разделе один пункт — «Настройка...».
        // Наши экраны (палитра, настройка клавиш) в меню не выдумываются.
        entries: &[MenuEntry::Missing("Настройка…", "")],
    },
    MenuSection {
        id: "tools_menu",
        title: "Инструменты",
        // Состав — по скриншоту TC. Три пункта, помеченные на скриншоте вопросами («Информация о
        // системе», «Метка диска…», «Поиск отдельным процессом…»), в меню не взяты: пользователь
        // сомневается, нужны ли они и кроссплатформенны ли. Решение записано в `GAPS.md`.
        entries: &[
            MenuEntry::Missing("Список команд", ""),
            MenuEntry::Item(Command::SearchFiles),
            // Две двери к тому же поиску: попадания панелью и сохранённые условия (`FM-69`, `FM-65`).
            MenuEntry::Item(Command::SearchToPanel),
            MenuEntry::Item(Command::SearchSaveQuery),
            MenuEntry::Item(Command::SearchQueries),
            MenuEntry::Missing("Синхронизировать каталоги…", ""),
            MenuEntry::Separator,
            MenuEntry::Missing("Права доступа", ""),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ClipboardCut),
            MenuEntry::Item(Command::ClipboardCopy),
            MenuEntry::Item(Command::Paste),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ClipboardNames),
            MenuEntry::Item(Command::ClipboardNamesPaths),
            MenuEntry::Item(Command::ClipboardNamesUnc),
            MenuEntry::Item(Command::ClipboardSourcePath),
            MenuEntry::Item(Command::ClipboardTargetPath),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ColumnsSave),
            MenuEntry::Item(Command::ColumnsSaveAnsi),
            MenuEntry::Item(Command::ColumnsCopy),
            MenuEntry::Item(Command::ColumnsCopyPaths),
            MenuEntry::Item(Command::ColumnsCopyUnc),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CommandLinePath),
            MenuEntry::Item(Command::CommandLinePrev),
            MenuEntry::Item(Command::CommandLineNext),
            MenuEntry::Item(Command::CommandLineClear),
            MenuEntry::Item(Command::CommandLineRun),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CommandLineConsole),
            MenuEntry::Separator,
            // Терминал открывает система: pty не делаем (решение пользователя).
            MenuEntry::Item(Command::OpenTerminalHere),
        ],
    },
    MenuSection {
        id: "own",
        title: "Навигатор",
        // Раздел для того, чего в TC нет вовсе (round 56). Пользователь: «сделай
        // что-то под наши уникальные пункты, назови как хочешь — на тестировании
        // я сразу вижу своё». Поэтому у наших команд одно место, а не отстойник.
        entries: &[
            MenuEntry::Item(Command::CommandPalette),
            MenuEntry::Item(Command::KeySettings),
            MenuEntry::Separator,
            MenuEntry::Item(Command::CleanParts),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ReopenTab),
            MenuEntry::Separator,
            MenuEntry::Item(Command::ToggleHidden),
            MenuEntry::Item(Command::FocusFilter),
            MenuEntry::Separator,
            // `FM-95`: двери, которые были только у протокола (`search regex`,
            // `edit replace-regex`, `snapshot`), получили вход из окна. Живут в «Custom»:
            // в TC таких пунктов нет, а в TC-разделах у нас только карта TC (I14).
            MenuEntry::Item(Command::ToggleSearchRegex),
            MenuEntry::Item(Command::ToggleReplaceRegex),
            MenuEntry::Item(Command::DirSnapshot),
            MenuEntry::Item(Command::CycleVerify),
            MenuEntry::Separator,
            // `FM-95`: экраны, у которых раньше была только дверь протокола.
            MenuEntry::Item(Command::TrashList),
            MenuEntry::Item(Command::LeftoverParts),
            MenuEntry::Item(Command::Recovery),
            MenuEntry::Item(Command::FindDuplicates),
        ],
    },
    MenuSection {
        id: "help",
        title: "Справка",
        // Состав — по скриншоту TC (round 56). Пункты пока подписи: справки у нас
        // нет. Раздел стоит у правого края меню-бара, как в TC.
        entries: &[
            MenuEntry::Missing("Содержание", "F1"),
            MenuEntry::Missing("Горячие клавиши", ""),
        ],
    },
];

/// Разделы, где рабочих пунктов пока нет: только подписи плана. Список закрыт — новый раздел
/// без единого работающего пункта обязан быть здесь назван, иначе тест I14 краснеет.
pub const PLAN_SECTIONS: &[&str] = &["tools", "help"];

/// Разделы, которые в меню-баре стоят у правого края, а не в общем левом ряду.
///
/// В TC так стоит «Справка»: остальные разделы идут слева подряд, она — справа.
pub const RIGHT_SECTIONS: &[&str] = &["help"];

/// Команды, которым меню не место, и почему. Пусто в меню — не забыто, а решено.
pub const NOT_IN_MENU: &[(&str, &str)] = &[
    ("mark_stay", "клавиатурное действие — отметка пробелом без сдвига"),
    ("cursor_up", "курсор: клавиши без пункта меню (I14, KEYS §4)"),
    ("cursor_down", "курсор: клавиши без пункта меню"),
    ("cursor_left", "курсор: клавиши без пункта меню"),
    ("cursor_right", "курсор: клавиши без пункта меню"),
    ("cursor_last", "курсор: клавиши без пункта меню"),
    ("page_up", "курсор: клавиши без пункта меню"),
    ("page_down", "курсор: клавиши без пункта меню"),
    ("switch_pane", "Tab переключает панель, это не пункт меню"),
    ("menu_open", "F9 открывает меню, пункт в меню ему не нужен"),
    ("menu_files", "Alt+мнемоника: открывает раздел «Файлы», а не пункт"),
    ("menu_mark", "Alt+мнемоника: открывает раздел «Выделение»"),
    ("menu_go", "Alt+мнемоника: открывает раздел «Навигация»"),
    ("menu_show", "Alt+мнемоника: открывает раздел «Вид»"),
    ("menu_tabs", "Alt+мнемоника: открывает раздел «Вкладки»"),
    ("menu_config", "Alt+мнемоника: открывает раздел «Конфигурация»"),
    ("menu_tools", "Alt+мнемоника: открывает раздел «Инструменты»"),
    ("menu_own", "Alt+мнемоника: открывает раздел «Наше»"),
    ("menu_help", "Alt+мнемоника: открывает раздел «Справка»"),
    ("menu_close", "F10 и Escape закрывают меню"),
    ("clear_filter", "Escape: снятие нашего быстрого фильтра, в меню TC такого пункта нет"),
    ("go_to_other_pane", "Ctrl+I: переход в каталог другой панели — у TC для этого пункты «Открыть каталог в левой/правой панели»"),
    ("toggle_mark", "Insert: отметка клавишей; пункта «Отметить/снять» в меню TC нет"),
    // `FM-50`: обе функции наши — в TC нет ни режима чтения, ни бумаги окна. Пункты стоят в
    // разделе «Вид» **меню окон** `F3`/`F4` (`winmenu::WindowEntry::Toggle/Key`), а главное меню
    // остаётся картой TC (I14), поэтому места в нём им нет.
    ("toggle_reading_mode", "F11 в окнах F3/F4: пункт — в разделе «Вид» меню окна, в TC такой функции нет"),
    ("cycle_text_paper", "Ctrl+Shift+D в окнах F3/F4: пункт — в разделе «Вид» меню окна, в TC такой функции нет"),
    ("mark_up_extend", "Shift+Up: диапазон стрелками, в меню TC такого пункта нет"),
    ("mark_down_extend", "Shift+Down: диапазон стрелками, в меню TC такого пункта нет"),
    // Отстойник (round 50): пункты, которых на скриншоте меню TC нет, но команды
    // живут. Меню — карта TC, а не список всего, что умеет программа.
    ("copy", "файловая операция: в TC она на F5 и в контекстном меню, в меню «Файлы» её нет"),
    ("move", "файловая операция: F6, в меню «Файлы» TC её нет"),
    ("create_dir", "F7; на скрине меню «Файлы» нет «Создать каталог»"),
    ("create_file", "Shift+F4; на скрине меню «Файлы» нет"),
    ("delete", "F8; на скрине меню «Файлы» нет «Удалить»"),
    ("delete_permanent", "Shift+Delete; на скрине меню «Файлы» нет"),
    // Поиск и кегль окна текста: это клавиши `F3`/`F4`, а меню TC — про панели.
    ("find_text", "Ctrl+F в окне просмотра и правки: форма поиска, не пункт меню"),
    ("replace_text", "Ctrl+Shift+F: замена в правке, в меню панелей ей не место"),
    ("goto_line", "Ctrl+G: переход к строке в правке"),
    ("zoom_in", "Ctrl+= в окне F3/F4: кегль текста, шаг вверх"),
    ("zoom_out", "Ctrl+- в окне F3/F4: кегль текста, шаг вниз"),
    ("zoom_reset", "Ctrl+0 в окне F3/F4: кегль обратно к 100 %"),
    ("toggle_wrap", "Alt+Z в окне F3/F4: перенос длинных строк"),
    ("editor_new", "Ctrl+N в окне F4: новый пустой буфер правки"),
    // Клавиши окна правки (`F4`): меню панелей их не показывает, жить им там негде.
    ("reload_editor", "F5 в окне правки: перечитывание файла, а не каталога"),
    ("reload_viewer", "F5 в окне просмотра: перечитывание показанного файла"),
    ("toggle_viewer_ansi", "Ctrl+Shift+A: переключатель цветов в просмотре, не пункт меню"),
    ("toggle_viewer_raw", "Ctrl+Shift+M: разметка ↔ исходник в просмотре, не пункт меню"),
    ("overwrite_editor", "ответ на баннер «файл изменён снаружи», не пункт меню"),
    ("toggle_read_only", "режим окна правки, переключатель в его шапке"),
    ("toggle_line_ending", "клик по концам строк в статусе окна правки"),
    ("ignore_external_change", "кнопка баннера «изменён снаружи»"),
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
    Command::Quit,
];

/// Подпись команды в нижней строке — короче, чем в меню: там тесно.
/// В TC нижняя строка говорит «Копирование», «Перемещение», «Каталог», а меню — «Копировать»,
/// «Перенести», «Новый каталог»: это не разные команды, а разные подписи одного действия.
pub fn bottom_title(command: Command) -> &'static str {
    match command {
        Command::View => "Просмотр",
        Command::Edit => "Правка",
        Command::ReloadViewer => "Перечитать просмотр",
        Command::ToggleViewerAnsi => "ANSI-цвета",
        Command::ToggleViewerRaw => "Исходник",
        Command::ReloadEditor => "Перечитать файл",
        Command::OverwriteEditor => "Перезаписать файл",
        Command::ToggleReadOnly => "Только чтение",
        Command::ToggleLineEnding => "Концы строк",
        Command::IgnoreExternalChange => "Игнорировать изменение",
        Command::Copy => "Копирование",
        Command::Move => "Перемещение",
        Command::CreateDir => "Каталог",
        Command::Delete => "Удаление",
        Command::Quit => "Выход",
        other => title(other),
    }
}

/// Клавиша отмены и закрытия слоя — одна на всё приложение (`docs/UI.md` §4, `I20`).
/// Подпись живёт в модели, чтобы кнопка «Закрыть» в диалоге и в окнах `F3`/`F4` не писала
/// свою строку в трёх местах и не разошлась с картой клавиш.
pub const CLOSE_KEY: &str = "Esc";

/// Клавиша записи файла в окне правки. `F2` разбирает само окно (`tn-shell::editor`), а не команда
/// реестра, поэтому карта её не знает — но обработчик и подсказка кнопки обязаны называть одну
/// клавишу, иначе подсказка «Записать файл» со временем начнёт врать.
pub const SAVE_KEY: &str = "F2";

/// Подпись подсказки кнопки: «название (клавиша)» — одной строкой, из модели.
///
/// Подсказка кнопки — такая же подпись, как пункт меню, поэтому собирается здесь, а не в окне:
/// название даёт [`title`], клавишу — эффективная карта (`KeyMap::primary_label`). Нет клавиши
/// (или она оказалась пустой) — подсказка без хвоста: висящего `·`, пустых скобок и «()» не бывает,
/// иначе переназначение клавиши в `Ctrl+Shift+K` оставляло бы на кнопке мусор.
pub fn tooltip(title: &str, key: Option<&str>) -> String {
    match key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => format!("{title} ({key})"),
        None => title.to_string(),
    }
}

/// Название пункта меню для команды. Текст живёт здесь, а не в вьюхе.
pub fn title(command: Command) -> &'static str {
    match command {
        Command::View => "Просмотр",
        Command::Edit => "Правка",
        Command::ReloadEditor => "Перечитать файл",
        Command::ReloadViewer => "Перечитать просмотр",
        Command::ToggleViewerAnsi => "ANSI-цвета",
        Command::ToggleViewerRaw => "Разметка / исходник",
        Command::OverwriteEditor => "Перезаписать файл",
        Command::ToggleReadOnly => "Только чтение",
        Command::ToggleLineEnding => "Концы строк",
        Command::IgnoreExternalChange => "Игнорировать изменение",
        Command::Copy => "Копировать",
        Command::Move => "Перенести",
        Command::Delete => "Удалить",
        Command::DeletePermanent => "Удалить окончательно",
        Command::CreateDir => "Новый каталог",
        Command::CreateFile => "Новый файл",
        Command::Rename => "Переименовать…",
        Command::MassRename => "Групповое переименование…",
        Command::Properties => "Показать диалог свойств",
        Command::Refresh => "Обновить содержимое панели",
        Command::ClipboardCopy => "Копировать выбранные файлы в буфер",
        Command::ClipboardCut => "Вырезать выбранные файлы в буфер",
        Command::Paste => "Вставить из буфера в текущий каталог",
        Command::Quit => "Выход",
        Command::ToggleMark => "Отметить / снять",
        Command::ToggleMarkStay => "Отметить и посчитать",
        Command::MarkMask => "Выделить группу…",
        Command::UnmarkMask => "Снять выделение группы…",
        Command::InvertMarks => "Инвертировать выделение",
        Command::MarkAll => "Выделить всё",
        Command::ClearMarks => "Снять всё выделение",
        Command::MarkSameExtension => "Выделить файлы/папки по расширению",
        Command::UnmarkSameExtension => "Снять выделение по расширению",
        Command::SortByName => "По имени",
        Command::SortByType => "По типу",
        Command::SortByModified => "По дате/времени",
        Command::SortBySize => "По размеру",
        Command::SortUnsorted => "Без сортировки",
        Command::BranchView => "Показать все файлы без подкаталогов",
        Command::MarkSameName => "Выделить все файлы по имени",
        Command::UnmarkSameName => "Снять выделение по имени",
        Command::MarkSameNameExt => "Выделить все файлы по имени+расширению",
        Command::MarkSamePath => "Выделить все файлы с этим путём",
        Command::UnmarkSamePath => "Снять всё выделение с этим путём",
        Command::ViewBrief => "Краткий",
        Command::ViewDetailed => "Подробный",
        Command::ViewThumbnails => "Просмотр эскизов",
        Command::ThumbsRefresh => "Обновить выбранные эскизы",
        Command::QuickView => "Быстрый просмотр",
        Command::FilterMarked => "Показать только выделенные объекты",
        Command::MarkFiles => "Выделить всё (файлы)",
        Command::UnmarkFiles => "Снять всё выделение (файлы)",
        Command::InvertFiles => "Инвертировать выделение (файлы)",
        Command::NextMarked => "Перейти к следующему выделенному файлу",
        Command::PreviousMarked => "Перейти к предыдущему выделенному файлу",
        Command::SaveSelection => "Сохранить выделение",
        Command::RestoreSelection => "Восстановить выделение",
        Command::CompareByContent => "Сравнить по содержимому…",
        Command::ChecksumsCount => "Посчитать CRC-суммы (SHA, MD5 и пр.)…",
        Command::ChecksumsVerify => "Проверить CRC-суммы (SHA, MD5 и пр.)…",
        Command::SplitFile => "Разбить файл…",
        Command::JoinFiles => "Собрать файлы…",
        Command::Attributes => "Изменить атрибуты…",
        Command::Shortcut => "Создать ярлык…",
        Command::UnmarkSameNameExt => "Снять выделение по имени+расширению",
        Command::ToggleHidden => "Скрытые файлы",
        Command::FocusFilter => "Быстрый фильтр",
        Command::ClearFilter => "Снять фильтр",
        Command::Activate => "Запуск файла под курсором",
        Command::Leave => "Перейти в родительский каталог",
        Command::HistoryBack => "Назад",
        Command::HistoryForward => "Вперёд",
        Command::GoToRoot => "Перейти в корневой каталог",
        Command::GoToOtherPane => "В каталог другой панели",
        Command::SwapPanes => "Поменять местами панели (активные вкладки)",
        Command::SwapPanesAll => "Поменять местами панели (все вкладки)",
        Command::TargetEqualsSource => "Получатель = Источнику",
        Command::ReverseSort => "В обратном порядке",
        Command::OpenInLeft => "Открыть каталог/архив в левой панели",
        Command::CompareDirs => "Сравнить каталоги",
        Command::CompareDirsRecursive => "Сравнить с учётом подкаталогов",
        Command::CompareDirsHideSame => "Сравнить, скрыв одинаковые файлы",
        Command::ClipboardNames => "Копировать имена файлов в буфер",
        Command::ClipboardNamesPaths => "Копировать имена файлов с путями",
        Command::ClipboardNamesUnc => "Копировать имена файлов с UNC-путями",
        Command::ClipboardSourcePath => "Копировать в буфер путь источника",
        Command::ClipboardTargetPath => "Копировать в буфер путь получателя",
        Command::ColumnsSave => "Сохранить содержимое всех колонок в файл (Юникод)",
        Command::ColumnsSaveAnsi => "Сохранить содержимое всех колонок в файл (ANSI)",
        Command::ColumnsCopy => "Копировать содержимое всех колонок",
        Command::ColumnsCopyPaths => "Копировать все колонки (полные пути)",
        Command::ColumnsCopyUnc => "Копировать все колонки (UNC-пути)",
        Command::OpenTerminalHere => "Открыть терминал здесь",
        Command::SaveSelectionFile => "Сохранить выделение в файл (Юникод)…",
        Command::SaveSelectionFileAnsi => "Сохранить выделение в файл (ANSI)…",
        Command::LoadSelectionFile => "Загрузить выделение из файла…",
        Command::LoadSelectionClipboard => "Загрузить выделение из буфера",
        Command::CommandLinePath => "Копировать путь в командную строку",
        Command::CommandLinePrev => "Предыдущая командная строка",
        Command::CommandLineNext => "Следующая командная строка",
        Command::CommandLineClear => "Очистить командную строку",
        Command::CommandLineRun => "Выполнить командную строку",
        Command::CommandLineConsole => "Открыть командную консоль",

        Command::ActivateLeft => "Левая панель",
        Command::ActivateRight => "Правая панель",
        Command::PanelsStacked => "Панели одна над другой",
        Command::PanelsEqualSize => "Установить размеры панелей одинаковыми",
        Command::HideInactivePane => "Скрыть неактивную панель",
        Command::DirectoryTree => "Дерево каталогов",
        Command::SyncDirs => "Синхронная смена каталогов в панелях",
        Command::WatchDirs => "Включить слежение за каталогами",
        Command::HistoryList => "История каталогов",
        Command::HistoryListAll => "История каталогов без прореживания",
        Command::Favorites => "Избранные каталоги",
        Command::DrivesLeft => "Выбрать диск левой панели",
        Command::DrivesRight => "Выбрать диск правой панели",
        Command::NextDrive => "Перейти к следующему диску (C->D)",
        Command::PrevDrive => "Перейти к предыдущему диску (C<-D)",
        Command::EditPath => "Редактировать путь в заголовке панели",
        Command::NavChains => "Активизировать цепочки навигации",
        Command::LockTab => "Блокировка/Разблокировка вкладки",
        Command::PartialLockTab => "Частичная блокировка/Разблокировка",
        Command::NewTabBackground => "Новая вкладка для текущей папки в фоне",
        Command::BranchSelected => "Показать все файлы без подкаталогов (в выделенном)",
        Command::FilterAll => "Все файлы",
        Command::FilterPrograms => "Программы",
        Command::FilterImages => "Изображения",
        Command::FilterDialog => "Фильтр…",
        Command::ExcludeList => "Использовать список исключений файловых имён",
        Command::DirSizesAll => "Подсчитать размеры всех подкаталогов",
        Command::OpenUnderCursor => "Открыть каталог/архив под курсором",

        Command::OpenInRight => "Открыть каталог/архив в правой панели",
        Command::NewTab => "Новая вкладка для текущей папки",
        Command::OpenTabHere => "Открыть папку в новой вкладке",
        Command::OpenTabHereOther => "Открыть папку в новой вкладке (другая панель)",
        Command::CloseTab => "Закрыть вкладку",
        Command::CloseAllTabs => "Закрыть все вкладки",
        Command::NextTab => "Переключиться на следующую вкладку",
        Command::PrevTab => "Переключиться на предыдущую вкладку",
        Command::ReopenTab => "Вернуть закрытую вкладку",
        Command::SwitchPane => "Другая панель",
        Command::CommandPalette => "Палитра команд",
        Command::KeySettings => "Настройка клавиш",
        Command::CleanParts => "Убрать остатки операций",
        // `FM-95`: подпись называет режим, в который переключит, — как `✓` у переключателей.
        Command::ToggleSearchRegex => "Поиск: шаблон вместо подстроки",
        Command::ToggleReplaceRegex => "Замена: шаблон вместо подстроки",
        Command::DirSnapshot => "Снимок каталога и сравнение",
        Command::CycleVerify => "Проверка копии: следующая ступень",
        Command::TrashList => "Корзина…",
        Command::LeftoverParts => "Остатки прерванных операций…",
        Command::Recovery => "Возврат после аварии…",
        Command::FindDuplicates => "Одинаковые файлы…",
        Command::DirSize => "Подсчитать занимаемое место",
        Command::SearchFiles => "Поиск файлов…",
        Command::SearchToPanel => "Попадания панелью",
        Command::SearchSaveQuery => "Сохранить запрос как…",
        Command::SearchQueries => "Сохранённые запросы…",
        Command::MarkUpExtend => "Отметить вверх",
        Command::MarkDownExtend => "Отметить вниз",
        Command::MenuOpen => "Меню",
        // Alt-мнемоники: подпись — раздел, который они открывают.
        Command::MenuFiles => "Меню «Файлы»",
        Command::MenuMark => "Меню «Выделение»",
        Command::MenuGo => "Меню «Навигация»",
        Command::MenuShow => "Меню «Вид»",
        Command::MenuTabs => "Меню «Вкладки»",
        Command::MenuConfig => "Меню «Конфигурация»",
        Command::MenuTools => "Меню «Инструменты»",
        Command::MenuOwn => "Меню «Навигатор»",
        Command::MenuHelp => "Меню «Справка»",
        Command::ContextMenu => "Показать контекстное меню",
        Command::MenuClose => "Закрыть меню",
        Command::CursorUp => "Курсор вверх",
        Command::CursorDown => "Курсор вниз",
        Command::CursorLeft => "Курсор влево",
        Command::CursorRight => "Курсор вправо",
        Command::CursorFirst => "Поместить курсор на первый файл в списке",
        Command::CursorLast => "В конец",
        Command::PageUp => "Страница вверх",
        Command::PageDown => "Страница вниз",
        Command::FindText => "Найти в тексте…",
        Command::ReplaceText => "Заменить в тексте…",
        Command::GotoLine => "Перейти к строке…",
        Command::ZoomIn => "Крупнее",
        Command::ZoomOut => "Мельче",
        Command::ZoomReset => "Кегль 100 %",
        Command::ToggleWrap => "Перенос строк",
        Command::ToggleReadingMode => "Режим чтения",
        Command::CycleTextPaper => "Бумага окон",
        Command::EditorNew => "Новый файл в правке",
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
    // Близость решает, что запустит `Enter`: точное название выше префикса,
    // префикс выше подстроки, короткое — выше длинного. Без этого на запрос
    // «копир» первым стоял «Копировать путь в командную строку».
    let mut pairs: Vec<(u8, usize, PaletteItem)> = Command::ALL
        .iter()
        .copied()
        .filter_map(|command| {
            let title = title(command);
            let lower = title.to_lowercase();
            let rank = if needle.is_empty() || lower == needle {
                0
            } else if lower.starts_with(&needle) {
                1
            } else if lower.contains(&needle) {
                2
            } else if command.id().contains(&needle) {
                3
            } else {
                return None;
            };
            Some((
                rank,
                lower.chars().count(),
                PaletteItem {
                    command,
                    title,
                    key: keymap.primary_label(command),
                },
            ))
        })
        .collect();
    pairs.sort_by_key(|(rank, len, _)| (*rank, *len));
    pairs.into_iter().map(|(_, _, item)| item).collect()
}

/// Строка меню вместе с тем, что о ней надо знать вьюхе.
/// Три колонки: `marker` — `✗` фиксированной ширины, чтобы названия стояли на одной вертикали;
/// `title` — влево; `key` — вправо по общей границе. `text` — те же три колонки одной строкой:
/// им пользуется текстовый экран, по нему же проверяется выравнивание в тестах.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuLine {
    pub text: String,
    pub title: String,
    pub key: Option<String>,
    /// Пункт без функции: рисуется с `✗` и не выбирается.
    pub missing: bool,
    /// Пункт под выбором: сюда придёт `Enter`.
    pub selected: bool,
    /// Заголовок раздела (`== Файлы ==`): в выпадающем меню окна он не нужен.
    pub header: bool,
    /// По этой строке нельзя «встать»: разделитель или пункт без функции.
    pub selectable: bool,
    /// Номер пункта (`MenuState::item`) для строки-пункта: окно по нему ставит
    /// выбор мышью и запускает пункт кликом. У разделителей и подписей — `None`.
    pub item: Option<usize>,
}

/// Строки меню для текстового экрана: клавиша резолвится из карты, литералов нет.
pub fn render(keymap: &KeyMap, section: usize) -> Vec<String> {
    render_view(keymap, section, usize::MAX)
        .into_iter()
        .map(|line| line.text)
        .collect()
}

/// Ширина колонки с крестиком: `✗` и пробел после него.
pub const MARKER_WIDTH: usize = 2;

/// Ширина названия и клавиши в разделе — по самой длинной строке раздела. Считаются на раздел,
/// а не на всё меню: иначе в «Вид» между названием и `Ctrl+F1` была бы дырка в тридцать знаков.
fn widths(keymap: &KeyMap, section: &MenuSection) -> (usize, usize) {
    let mut title_width = 0;
    let mut key_width = 0;
    for entry in section.entries {
        match entry {
            MenuEntry::Item(command) => {
                title_width = title_width.max(title(*command).chars().count());
                if let Some(key) = keymap.primary_label(*command) {
                    key_width = key_width.max(key.chars().count());
                }
            }
            MenuEntry::Missing(title, key) => {
                title_width = title_width.max(title.chars().count());
                key_width = key_width.max(key.chars().count());
            }
            MenuEntry::Separator => {}
        }
    }
    (title_width, key_width)
}

/// То же, но с выбором: `selected_item` — номер пункта, как в `MenuState::item`.
pub fn render_view(keymap: &KeyMap, section: usize, selected_item: usize) -> Vec<MenuLine> {
    let mut lines = Vec::new();
    let Some(section_ref) = SECTIONS.get(section) else {
        return lines;
    };
    lines.push(MenuLine {
        text: format!("== {} ==", section_ref.title),
        title: section_ref.title.to_string(),
        key: None,
        missing: false,
        selected: false,
        header: true,
        selectable: false,
        item: None,
    });
    let (title_width, key_width) = widths(keymap, section_ref);
    let mut item = 0;
    for entry in section_ref.entries {
        let line = match entry {
            MenuEntry::Item(command) => {
                let mut line = row(
                    None,
                    title(*command),
                    keymap.primary_label(*command),
                    item == selected_item,
                    title_width,
                    key_width,
                );
                // Номер пункта нужен окну: им мышь ставит выбор и запускает пункт.
                line.item = Some(item);
                item += 1;
                line
            }
            MenuEntry::Missing(title, key) => {
                let key = (!key.is_empty()).then(|| (*key).to_string());
                row(Some('✗'), title, key, false, title_width, key_width)
            }
            MenuEntry::Separator => MenuLine {
                text: format!("  {}", "─".repeat(title_width + key_width + 2)),
                title: String::new(),
                key: None,
                missing: false,
                selected: false,
                header: false,
                selectable: false,
                item: None,
            },
        };
        lines.push(line);
    }
    lines
}

/// Одна строка меню: крестик в своей колонке, название слева, клавиша справа.
fn row(
    marker: Option<char>,
    title: &str,
    key: Option<String>,
    selected: bool,
    title_width: usize,
    key_width: usize,
) -> MenuLine {
    // Номер пункта проставит `render_view`: он один знает счёт.
    let marker_text = match marker {
        Some(mark) => format!("{mark}{}", " ".repeat(MARKER_WIDTH - mark.len_utf8().min(1))),
        None => " ".repeat(MARKER_WIDTH),
    };
    // Название добивается пробелами до общей ширины, клавиша — вправо: так
    // названия стоят на одной оси, а клавиши заканчиваются на одной.
    let mut text = format!("{marker_text}{title:<title_width$}");
    if let Some(key) = key.as_ref() {
        text.push_str(&format!("  {key:>key_width$}"));
    }
    MenuLine {
        text: text.trim_end().to_string(),
        title: title.to_string(),
        key,
        missing: marker.is_some(),
        selected,
        header: false,
        selectable: marker.is_none(),
        item: None,
    }
}

/// Нижняя строка: клавиша из карты плюс название (`F5 Копировать`).
/// Только то, что работает: пометку «не реализовано» дописывать нельзя — строка растягивается
/// на всю ширину и переносится, съедая панели. В меню и в справке такой пункт остаётся с пометкой.
pub fn bottom_bar(keymap: &KeyMap) -> Vec<String> {
    BOTTOM_BAR
        .iter()
        .map(|command| match keymap.primary_label(*command) {
            Some(key) => format!("{key} {}", bottom_title(*command)),
            None => bottom_title(*command).to_string(),
        })
        .collect()
}

/// Команды нижней строки — для тестов и справки.
pub fn bottom_bar_commands() -> &'static [Command] {
    BOTTOM_BAR
}

/// Все команды, которые меню показывает (работающие и запланированные).
pub fn menu_commands() -> Vec<Command> {
    let mut out = Vec::new();
    for section in SECTIONS {
        for entry in section.entries {
            if let MenuEntry::Item(command) = entry {
                out.push(*command);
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
    fn every_section_has_a_working_item_or_is_declared_planned() {
        // Раздел из одних крестиков — это честная карта плана, но только если он
        // назван в `PLAN_SECTIONS`. Иначе пустой раздел появлялся бы молча.
        for section in SECTIONS {
            let live = section
                .entries
                .iter()
                .filter(|entry| matches!(entry, MenuEntry::Item(_)))
                .count();
            if PLAN_SECTIONS.contains(&section.id) {
                assert_eq!(
                    live, 0,
                    "раздел «{}» назван планом, а в нём рабочие пункты",
                    section.title
                );
                assert!(
                    section
                        .entries
                        .iter()
                        .all(|entry| matches!(entry, MenuEntry::Item(_) | MenuEntry::Missing(..) | MenuEntry::Separator)),
                    "в плане только подписи и разделители"
                );
            } else {
                assert!(live > 0, "раздел «{}» из одних крестиков", section.title);
                assert!(
                    !PLAN_SECTIONS.contains(&section.id),
                    "рабочий раздел не может быть объявлен планом"
                );
            }
        }
    }

    #[test]
    fn the_help_section_stands_at_the_right_edge() {
        // Требование пользователя (round 56): «остальное всё по левому, только
        // справка справа». Правая группа — хвост списка разделов: меню-бар рисует
        // её после распорки, поэтому порядок здесь и есть раскладка.
        assert!(!RIGHT_SECTIONS.is_empty(), "справа что-то есть");
        let first_right = SECTIONS
            .iter()
            .position(|section| RIGHT_SECTIONS.contains(&section.id))
            .expect("правый раздел есть");
        assert!(
            SECTIONS[first_right..]
                .iter()
                .all(|section| RIGHT_SECTIONS.contains(&section.id)),
            "правые разделы идут хвостом, без левых между ними"
        );
        assert_eq!(
            SECTIONS.last().map(|section| section.id),
            Some("help"),
            "последний раздел бара — «Справка»"
        );
        // «Наше» — не TC: в нём только наши команды, и он левый.
        let own = SECTIONS
            .iter()
            .find(|section| section.id == "own")
            .expect("раздел «Наше» есть");
        assert!(!RIGHT_SECTIONS.contains(&own.id), "«Наше» стоит слева");
        assert_eq!(own.title, "Навигатор");
    }

    #[test]
    fn a_missing_item_is_marked_and_cannot_be_chosen() {
        // Требование меню: у пункта без функции крестик впереди, и выбрать его
        // нельзя. Проверяется и разметка строки, и отсутствие у неё выбора.
        let map = KeyMap::default_map();
        let lines = render_view(&map, 0, usize::MAX);
        let missing: Vec<&MenuLine> = lines.iter().filter(|line| line.missing).collect();
        assert!(!missing.is_empty(), "в «Файлы» есть подписи плана");
        for line in missing {
            assert!(line.text.starts_with('✗'), "крестик впереди: {:?}", line.text);
            assert!(!line.selectable, "пункт с крестиком не выбирается");
            assert!(!line.selected, "и не подсвечивается");
        }
        // Работающие пункты крестика не несут.
        for line in lines.iter().filter(|line| line.selectable) {
            assert!(!line.text.starts_with('✗'), "{:?}", line.text);
        }
    }

    #[test]
    fn titles_stand_on_one_axis_and_keys_end_on_one() {
        // Колонки: крестик (или пробел), название с одного места, клавиша справа.
        // Без этого меню с крестиками «плясало» бы влево-вправо.
        let map = KeyMap::default_map();
        for (index, section) in SECTIONS.iter().enumerate() {
            let lines = render_view(&map, index, usize::MAX);
            let titles: Vec<&MenuLine> = lines
                .iter()
                .filter(|line| !line.header && !line.title.is_empty())
                .collect();
            if titles.is_empty() {
                // Раздел есть в меню-баре TC, но состава у нас ещё нет
                // («Инструменты», «Задачи»): выравнивать нечего.
                assert!(
                    PLAN_SECTIONS.contains(&section.id),
                    "пустой раздел обязан быть объявлен плановым: {}",
                    section.title
                );
                continue;
            }
            let columns: HashSet<usize> = titles
                .iter()
                .map(|line| {
                    line.text
                        .chars()
                        .position(|ch| !matches!(ch, ' ' | '✗'))
                        .unwrap_or(0)
                })
                .collect();
            assert_eq!(
                columns.len(),
                1,
                "названия раздела {index} на разных осях: {columns:?}"
            );
            assert_eq!(
                columns.into_iter().next(),
                Some(MARKER_WIDTH),
                "название начинается сразу после колонки с крестиком"
            );
            // Клавиши заканчиваются на одной правой границе.
            let ends: HashSet<usize> = titles
                .iter()
                .filter(|line| line.key.is_some())
                .map(|line| line.text.chars().count())
                .collect();
            assert!(ends.len() <= 1, "клавиши раздела {index} кончаются по-разному: {ends:?}");
        }
    }

    #[test]
    fn the_menu_marks_what_is_not_done_and_only_that() {
        // Меню не обещает того, чего нет: сделанное — рабочий пункт, несделанное —
        // подпись с крестиком. Пометки «(не реализовано)» больше нет: её место
        // занял крестик в отдельной колонке.
        let entries = || SECTIONS.iter().flat_map(|section| section.entries);
        for command in [
            Command::View,
            Command::Edit,
            Command::Properties,
            Command::MassRename,
        ] {
            assert!(
                entries().any(|entry| matches!(entry, MenuEntry::Item(c) if *c == command)),
                "{command:?} работает и обязан быть рабочим пунктом"
            );
        }

        let map = KeyMap::default_map();
        let files = render(&map, 0);
        for title in [
            "Просмотр",
            "Правка",
            "Показать диалог свойств",
            "Групповое переименование…",
            "Переименовать…",
        ] {
            assert!(
                files.iter().any(|line| line.contains(title)),
                "{title} в меню: {files:?}"
            );
        }
        assert!(
            !files.iter().any(|line| line.contains("не реализовано")),
            "пометки текстом больше нет — есть крестик: {files:?}"
        );
        // Подписи плана в меню есть и они крестиком помечены.
        assert!(files.iter().any(|line| line.starts_with('✗')), "{files:?}");
    }

    #[test]
    fn the_selected_item_is_the_item_not_the_line() {
        // Живой скриншот: меню открывалось, `Enter` бил по «Просмотр», а подсветки
        // не было видно. Причина — сравнение номера пункта с номером строки:
        // между ними заголовок раздела и разделители.
        let map = KeyMap::default_map();

        // `item = 0` — «Запуск файла под курсором» (первая строка раздела).
        let view = render_view(&map, 0, 0);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(selected.len(), 1, "выбран ровно один пункт: {view:?}");
        assert!(selected[0].contains("Запуск файла под курсором"), "{selected:?}");

        // Второй пункт — «Изменить атрибуты…» (round 58: был подписью плана),
        // третий — «Показать диалог свойств»: разделитель и подписи плана
        // пунктами не считаются, `Enter` до них не доходит.
        let view = render_view(&map, 0, 1);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert!(selected[0].contains("Изменить атрибуты"), "{selected:?}");
        assert!(!view[0].selected, "заголовок не выбирается: {:?}", view[0]);

        let view = render_view(&map, 0, 2);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert!(selected[0].contains("Показать диалог свойств"), "{selected:?}");

        // Четвёртый — «Подсчитать занимаемое место».
        let view = render_view(&map, 0, 3);
        let selected: Vec<&str> = view
            .iter()
            .filter(|line| line.selected)
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(selected.len(), 1, "{view:?}");
        assert!(selected[0].contains("Подсчитать занимаемое место"), "{selected:?}");

        // Раздел из одних подписей плана: выбрать нечего, и это не ошибка.
        let planned = SECTIONS
            .iter()
            .position(|section| PLAN_SECTIONS.contains(&section.id))
            .expect("раздел плана есть");
        let view = render_view(&map, planned, 0);
        assert_eq!(view.iter().filter(|line| line.selected).count(), 0);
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
        // В нижней строке только работающее: подписи плана (с крестиком) сюда
        // не попадают вовсе, даже если у них есть своя клавиша в TC.
        let planned: Vec<&str> = SECTIONS
            .iter()
            .flat_map(|section| section.entries)
            .filter_map(|entry| match entry {
                MenuEntry::Missing(title, _) => Some(*title),
                _ => None,
            })
            .collect();
        for line in &bar {
            assert!(
                !planned.iter().any(|title| line.contains(title)),
                "нижняя строка обещает пункт плана: {line}"
            );
        }
        for (title, key) in [("Просмотр", "F3"), ("Правка", "F4")] {
            assert!(
                bar.iter().any(|line| line.contains(title) && line.contains(key)),
                "{title} в подсказке есть: {bar:?}"
            );
        }
        assert_eq!(bar.len(), BOTTOM_BAR.len(), "скрывать больше нечего: {bar:?}");
        // Каждая подпись — про работающий пункт.
        assert!(bar.iter().all(|line| !line.contains("не реализовано")));
    }

    #[test]
    fn bottom_bar_shows_keys_from_the_map_not_literals() {
        let map = KeyMap::default_map();
        let bar = bottom_bar(&map);
        assert_eq!(bar.len(), BOTTOM_BAR.len(), "все подсказки рабочие");
        // Клавиша — из карты, подпись — из `bottom_title` (в TC нижняя строка
        // говорит «Копирование», а меню — «Копировать», round 57).
        assert_eq!(bar[0], "F3 Просмотр", "подпись берётся из карты");
        assert_eq!(bar[2], "F5 Копирование", "подпись берётся из карты");
        assert_eq!(bar[1], "F4 Правка");
        assert_eq!(bar[3], "F6 Перемещение");
        assert_eq!(bar[4], "F7 Каталог");
        assert_eq!(bar[5], "F8 Удаление");
        assert_eq!(bar[6], "Alt+F4 Выход", "последняя ячейка — выход, как в TC");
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

    #[test]
    fn a_tooltip_is_the_title_and_the_key_from_the_effective_map() {
        // Название — из `title`, клавиша — из карты: кнопка и меню говорят одним текстом.
        let map = KeyMap::default_map();
        let label = map.primary_label(Command::Refresh);
        assert_eq!(
            tooltip(title(Command::Refresh), label.as_deref()),
            "Обновить содержимое панели (Ctrl+R)",
            "название — из `title`, клавиша — из карты, а не из литерала в окне"
        );

        // Переназначение видно сразу: подсказка собирается на каждый кадр из той же карты.
        let mut remapped = KeyMap::default_map();
        remapped.rebind(
            Command::Refresh,
            crate::keys::Chord::parse("ctrl-shift-r").expect("клавиша разбирается"),
        );
        let label = remapped.primary_label(Command::Refresh);
        assert_eq!(
            tooltip(title(Command::Refresh), label.as_deref()),
            "Обновить содержимое панели (Ctrl+Shift+R)",
            "новая клавиша доходит до подсказки без перезапуска"
        );
    }

    #[test]
    fn a_tooltip_without_a_key_has_no_dangling_tail() {
        // Клавиши нет — ни скобок, ни висящего разделителя: так выглядят кнопки без привязки.
        assert_eq!(tooltip("Обновить", None), "Обновить");
        assert_eq!(tooltip("Обновить", Some("")), "Обновить", "пустая подпись — нет клавиши");
        assert_eq!(tooltip("Обновить", Some("   ")), "Обновить", "пробелы — тоже пусто");
        assert!(!tooltip("Обновить", None).contains('('), "пустых скобок не бывает");
        assert!(!tooltip("Обновить", None).ends_with('·'), "висящего разделителя не бывает");
        // Кнопка без клавиши в карте — ровно название, без хвоста.
        assert_eq!(tooltip(title(Command::ToggleHidden), None), title(Command::ToggleHidden));
    }
}
