//! Реестр команд: одно действие — один вариант, независимо от входа
//! (клавиша, меню, палитра, протокол).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    CursorUp,
    CursorDown,
    CursorLeft,
    CursorRight,
    CursorFirst,
    CursorLast,
    PageUp,
    PageDown,
    Activate,
    Leave,
    HistoryBack,
    HistoryForward,
    NewTab,
    /// «Открыть папку в новой вкладке» (`Ctrl+↑`): каталог под курсором — в новой вкладке.
    OpenTabHere,
    /// То же, но вкладка открывается на другой панели (`Ctrl+Shift+↑`).
    OpenTabHereOther,
    CloseTab,
    /// Вернуть закрытую вкладку (`Ctrl+Shift+T`): в TC — привычка, у нас — история закрытий.
    ReopenTab,
    CloseAllTabs,
    NextTab,
    PrevTab,
    Refresh,
    SwitchPane,
    /// Активировать левую / правую панель (`Левая панель` / `Правая панель`).
    ActivateLeft,
    ActivateRight,
    /// «Панели одна над другой»: панели ставятся друг под друга (переключатель).
    PanelsStacked,
    /// «Установить размеры панелей одинаковыми».
    PanelsEqualSize,
    /// «Скрыть неактивную панель» (переключатель).
    HideInactivePane,
    /// Дерево каталогов в активной панели. Вход — или `Ctrl+F8`, или иконка
    /// в шапке панели: обе дороги в `toggle_directory_tree`, окно и протокол видят одно.
    DirectoryTree,
    /// «Синхронная смена каталогов в панелях» (переключатель).
    SyncDirs,
    /// «Включить слежение за каталогами» (переключатель).
    WatchDirs,
    /// «История каталогов»: список путей панели.
    HistoryList,
    /// «История каталогов без прореживания».
    HistoryListAll,
    /// «Избранные каталоги».
    Favorites,
    /// «Перейти к следующему / предыдущему диску».
    NextDrive,
    PrevDrive,
    /// «Выбрать диск» слева / справа (`Alt+F1`/`Alt+F2`): список дисков для панели.
    DrivesLeft,
    DrivesRight,
    /// «Редактировать путь в заголовке панели».
    EditPath,
    /// «Активизировать цепочки навигации»: список предков текущего каталога.
    NavChains,
    /// «Блокировка/Разблокировка вкладки» и частичная (переключатели).
    LockTab,
    PartialLockTab,
    /// «Новая вкладка для текущей папки в фоне».
    NewTabBackground,
    /// «Показать все файлы без подкаталогов (в выделенном)».
    BranchSelected,
    /// Пресеты быстрого фильтра: все файлы, программы, изображения, диалог.
    FilterAll,
    FilterPrograms,
    FilterImages,
    FilterDialog,
    /// «Использовать список исключений файловых имён» (переключатель).
    ExcludeList,
    /// «Подсчитать размеры всех подкаталогов».
    DirSizesAll,
    /// «Сравнить каталоги» — отчёт по двум панелям.
    CompareDirs,
    /// То же, но с обходом подкаталогов.
    CompareDirsRecursive,
    /// То же, но одинаковые файлы в отчёт не попадают.
    CompareDirsHideSame,
    /// «Сохранить выделение в файл (Юникод)…» — список путей.
    SaveSelectionFile,
    /// То же в ANSI: в терминах проекта — тот же список, но с `\r\n` (как ждёт Windows).
    SaveSelectionFileAnsi,
    /// «Загрузить выделение из файла…».
    LoadSelectionFile,
    /// «Загрузить выделение из буфера» — из нашего буфера путей.
    LoadSelectionClipboard,
    /// «Копировать имена файлов в буфер» — по имени в строке.
    ClipboardNames,
    /// «Копировать имена файлов с путями» — полный путь в каждой строке.
    ClipboardNamesPaths,
    /// «Копировать имена файлов с UNC-путями» — то же с префиксом `\\?\` на Windows.
    ClipboardNamesUnc,
    /// «Копировать в буфер путь источника» — каталог активной панели.
    ClipboardSourcePath,
    /// «Копировать в буфер путь получателя» — каталог второй панели.
    ClipboardTargetPath,
    /// «Сохранить содержимое всех колонок в файл (Юникод)».
    ColumnsSave,
    /// То же в ANSI: `\r\n` и только ASCII.
    ColumnsSaveAnsi,
    /// «Копировать содержимое всех колонок» — в системный буфер.
    ColumnsCopy,
    /// «Копировать все колонки (полные пути)».
    ColumnsCopyPaths,
    /// «Копировать все колонки (UNC-пути)».
    ColumnsCopyUnc,
    /// «Открыть терминал здесь»: системный терминал в каталоге панели.
    OpenTerminalHere,
    /// Командная строка: путь под курсором кладётся в неё (`Ctrl+P`).
    CommandLinePath,
    /// Предыдущая / следующая строка из истории ввода (`Ctrl+E`).
    CommandLinePrev,
    CommandLineNext,
    /// Очистить строку (`Esc` в строке).
    CommandLineClear,
    /// Выполнить строку и показать вывод.
    CommandLineRun,
    /// Открыть консоль: та же строка, но вывод остаётся в окне отчёта.
    CommandLineConsole,
    /// «Открыть каталог/архив под курсором» (`Ctrl+PgDn`).
    OpenUnderCursor,
    /// Поменять местами панели: активные вкладки (`Ctrl+U`).
    SwapPanes,
    /// Поменять местами панели целиком, со всеми вкладками (`Ctrl+Shift+U`).
    SwapPanesAll,
    /// «Получатель = Источнику»: правая панель идёт туда же, где левая.
    TargetEqualsSource,
    /// «В обратном порядке»: направление текущей сортировки меняется.
    ReverseSort,
    /// Открыть каталог под курсором в левой / правой панели (`Ctrl+←`/`Ctrl+→`).
    OpenInLeft,
    OpenInRight,
    GoToOtherPane,
    GoToRoot,
    ToggleHidden,
    SortByName,
    SortByType,
    SortByModified,
    SortBySize,
    SortUnsorted,
    /// Ветка: плоский список файлов вложенных каталогов (перенос из первой версии).
    BranchView,
    /// Выделение по имени: файлы с тем же именем, любое расширение.
    MarkSameName,
    /// «Выделить все файлы с этим путём» — файлы каталога строки под курсором.
    MarkSamePath,
    /// «Снять всё выделение с этим путём».
    UnmarkSamePath,
    UnmarkSameName,
    /// Выделение по имени+расширению: то же имя целиком, без учёта регистра.
    MarkSameNameExt,
    /// «Краткий» / «Подробный» — режим вида панели.
    ViewBrief,
    ViewDetailed,
    /// «Просмотр эскизов»: картинки миниатюрами (`Ctrl+Shift+F1`).
    ViewThumbnails,
    /// «Обновить выбранные эскизы»: пересчитать кэш для отмеченных.
    ThumbsRefresh,
    /// «Быстрый просмотр» (`Ctrl+Q`): содержимое строки под курсором рядом с панелью.
    QuickView,
    /// «Показать только выделенные объекты».
    FilterMarked,
    /// «Выделить всё (файлы)» / «Снять всё (файлы)» / «Инвертировать (файлы)».
    MarkFiles,
    UnmarkFiles,
    InvertFiles,
    /// «Перейти к следующему/предыдущему выделенному файлу».
    NextMarked,
    PreviousMarked,
    /// «Сохранить выделение» / «Восстановить выделение».
    SaveSelection,
    RestoreSelection,
    /// «Сравнить по содержимому…»: файл под курсором против файла другой панели.
    CompareByContent,
    /// «Посчитать CRC-суммы (SHA, MD5 и пр.)…» и «Проверить CRC-суммы…».
    ChecksumsCount,
    ChecksumsVerify,
    /// «Разбить файл…» и «Собрать файлы…».
    SplitFile,
    JoinFiles,
    /// «Изменить атрибуты…».
    Attributes,
    /// «Создать ярлык…».
    Shortcut,
    UnmarkSameNameExt,
    FocusFilter,
    ClearFilter,
    ToggleMark,
    ToggleMarkStay,
    MarkAll,
    ClearMarks,
    InvertMarks,
    MarkMask,
    UnmarkMask,
    MarkSameExtension,
    UnmarkSameExtension,
    View,
    Edit,
    /// Перечитать файл просмотра с диска (`F5` в окне `F3`).
    ReloadViewer,
    /// Показать или вырезать ANSI-последовательности в просмотре (`Ctrl+Shift+A`).
    ToggleViewerAnsi,
    /// Показать исходник вместо разметки Markdown (`Ctrl+Shift+M`).
    ToggleViewerRaw,
    /// Перечитать файл редактора с диска (`F5`): буфер заменяется тем, что на диске.
    ReloadEditor,
    /// Записать поверх изменившегося файла: сознательная перезапись вместо отказа.
    OverwriteEditor,
    /// Режим «только чтение» в редакторе (переключатель).
    ToggleReadOnly,
    /// Сменить концы строк `LF` ↔ `CRLF` (переключатель, как клик в статусе v0).
    ToggleLineEnding,
    /// Принять внешнее изменение как новую точку отсчёта, не перечитывая буфер.
    IgnoreExternalChange,
    /// Поиск по открытому тексту (`Ctrl+F`): одна форма для просмотра и правки.
    FindText,
    /// Замена по всему файлу (`Ctrl+Shift+F`): только в правке.
    ReplaceText,
    /// Переход к строке (`Ctrl+G`): только в правке.
    GotoLine,
    /// Крупнее текст в окне `F3`/`F4` (`Ctrl+=`). Шаги общие на оба окна.
    ZoomIn,
    /// Мельче текст в окне `F3`/`F4` (`Ctrl+-`).
    ZoomOut,
    /// Кегль обратно к 100 % (`Ctrl+0`).
    ZoomReset,
    /// Перенос длинных строк в окне `F3`/`F4` (`Alt+Z`).
    ToggleWrap,
    /// Режим чтения окон `F3`/`F4`: узкая колонка, воздух, убранный хром.
    ToggleReadingMode,
    /// Бумага окон `F3`/`F4` по кругу: `System → Dark → Light`.
    CycleTextPaper,
    EditorNew,
    Copy,
    Move,
    Delete,
    DeletePermanent,
    ClipboardCopy,
    ClipboardCut,
    Paste,
    CreateDir,
    CreateFile,
    Rename,
    MassRename,
    Properties,
    CommandPalette,
    KeySettings,
    CleanParts,
    /// Корзина: что в ней лежит и возврат на место.
    ///
    /// Дверь `trash-list` и `trash-restore` были первыми (I16) — и единственными: в меню
    /// не было ни следа корзины, а `F8` кладёт туда файлы. Человек не мог оттуда ничего
    /// достать без протокола.
    TrashList,
    /// Остатки прерванных операций: `.tn-part` в текущем каталоге.
    LeftoverParts,
    /// Возврат после аварии по журналу: что не закончилось и вернуть ли.
    Recovery,
    /// Поиск одинаковых файлов: отчёт группами, копии — рукой.
    FindDuplicates,
    DirSize,
    /// Поиск файлов по маске и содержимому (`Alt+F7`).
    SearchFiles,
    /// Показать попадания поиска панелью (`Ctrl+Shift+P`): из неё работают отметки и `F5`/`F6`.
    SearchToPanel,
    /// Сохранить условия поиска под именем (`Ctrl+Shift+S`).
    SearchSaveQuery,
    /// Список сохранённых запросов: запуск, удаление, переименование (`Alt+Shift+F7`).
    SearchQueries,
    /// Режим шаблона в форме поиска файлов: подстрока или выражение.
    ///
    /// Режим включают дверь `search regex on|off` (I16) и четвёртое поле формы поиска
    /// файлов; значение читается моделью, а не рендером: окно и TUI видят одно и то же.
    ToggleSearchRegex,
    /// Режим окна замены: подстрока или выражение.
    ///
    /// Открыть окно замены `Ctrl+Shift+F` мог, а переключить режим из окна — нет: режим
    /// меняла только дверь `edit replace-regex`. Команда ставит его из меню окна правки.
    ToggleReplaceRegex,
    /// Проверка копии после записи по кругу: `off → size → crc32 → sha256`.
    ///
    /// Режим был только дверью `verify off|size|crc32|sha256` и полем `state.transfer.verify`:
    /// человек видел его в отчёте, а включить из окна не мог. Команда двигает на шаг и
    /// пишет выбор туда же, куда дверь, — в `jobs`.
    CycleVerify,
    /// Снимок каталога активной панели: снять и сравнить с прошлым.
    ///
    /// Девять дверей `snapshot` были первыми (I16), а из окна не было ни одной: результат
    /// и сравнение рисовались, но открыть их было нечем. Команда снимает и сравнивает.
    DirSnapshot,
    MarkUpExtend,
    MarkDownExtend,
    /// `Shift+←`/`Shift+Home`: диапазон от якоря до первой строки.
    MarkFirstExtend,
    /// `Shift+→`/`Shift+End`: диапазон от якоря до последней строки.
    MarkLastExtend,
    MenuOpen,
    /// Alt-мнемоники меню-бара: `Alt+Ф`… — клавиши открывают раздел по имени,
    /// а не по номеру (номер зависит от состава меню, имя — нет).
    MenuFiles,
    MenuMark,
    MenuGo,
    MenuShow,
    MenuTabs,
    MenuConfig,
    MenuTools,
    MenuOwn,
    MenuHelp,
    ContextMenu,
    MenuClose,
    Quit,
}

impl Command {
    pub const ALL: &'static [Command] = &[
        Command::CursorUp,
        Command::CursorDown,
        Command::CursorLeft,
        Command::CursorRight,
        Command::CursorFirst,
        Command::CursorLast,
        Command::PageUp,
        Command::PageDown,
        Command::Activate,
        Command::Leave,
        Command::HistoryBack,
        Command::HistoryForward,
        Command::NewTab,
        Command::OpenTabHere,
        Command::OpenTabHereOther,
        Command::CloseTab,
        Command::ReopenTab,
        Command::CloseAllTabs,
        Command::NextTab,
        Command::PrevTab,
        Command::Refresh,
        Command::SwitchPane,
        Command::SwapPanes,
        Command::SwapPanesAll,
        Command::TargetEqualsSource,
        Command::ReverseSort,
        Command::OpenInLeft,
        Command::CompareDirs, Command::CompareDirsRecursive, Command::CompareDirsHideSame, Command::SaveSelectionFile, Command::SaveSelectionFileAnsi, Command::LoadSelectionFile, Command::LoadSelectionClipboard, Command::ClipboardNames, Command::ClipboardNamesPaths, Command::ClipboardNamesUnc, Command::ClipboardSourcePath, Command::ClipboardTargetPath, Command::ColumnsSave, Command::ColumnsSaveAnsi, Command::ColumnsCopy, Command::ColumnsCopyPaths, Command::ColumnsCopyUnc, Command::OpenTerminalHere, Command::CommandLinePath, Command::CommandLinePrev, Command::CommandLineNext, Command::CommandLineClear, Command::CommandLineRun, Command::CommandLineConsole,
        Command::ActivateLeft, Command::ActivateRight, Command::PanelsStacked, Command::PanelsEqualSize, Command::HideInactivePane, Command::DirectoryTree, Command::SyncDirs, Command::WatchDirs, Command::HistoryList, Command::HistoryListAll, Command::Favorites, Command::NextDrive, Command::PrevDrive, Command::DrivesLeft, Command::DrivesRight, Command::EditPath, Command::NavChains, Command::LockTab, Command::PartialLockTab, Command::NewTabBackground, Command::BranchSelected, Command::FilterAll, Command::FilterPrograms, Command::FilterImages, Command::FilterDialog, Command::ExcludeList, Command::DirSizesAll, Command::OpenUnderCursor,

        Command::OpenInRight,
        Command::GoToOtherPane,
        Command::GoToRoot,
        Command::ToggleHidden,
        Command::SortByName,
        Command::SortByType,
        Command::SortByModified,
        Command::SortBySize,
        Command::SortUnsorted,
        Command::BranchView,
        Command::MarkSameName,
        Command::MarkSamePath,
        Command::UnmarkSamePath,
        Command::UnmarkSameName,
        Command::MarkSameNameExt,
        Command::ViewBrief,
        Command::ViewDetailed,
        Command::ViewThumbnails,
        Command::ThumbsRefresh,
        Command::QuickView,
        Command::FilterMarked,
        Command::MarkFiles,
        Command::UnmarkFiles,
        Command::InvertFiles,
        Command::NextMarked,
        Command::PreviousMarked,
        Command::ReloadViewer,
        Command::ToggleViewerAnsi,
        Command::ToggleViewerRaw,
        Command::ReloadEditor,
        Command::OverwriteEditor,
        Command::ToggleReadOnly,
        Command::ToggleLineEnding,
        Command::IgnoreExternalChange,
        Command::SaveSelection,
        Command::RestoreSelection,
        Command::CompareByContent,
        Command::ChecksumsCount,
        Command::ChecksumsVerify,
        Command::SplitFile,
        Command::JoinFiles,
        Command::Attributes,
        Command::Shortcut,
        Command::UnmarkSameNameExt,
        Command::FocusFilter,
        Command::ClearFilter,
        Command::ToggleMark,
        Command::ToggleMarkStay,
        Command::MarkAll,
        Command::ClearMarks,
        Command::InvertMarks,
        Command::MarkMask,
        Command::UnmarkMask,
        Command::MarkSameExtension,
        Command::UnmarkSameExtension,
        Command::View,
        Command::Edit,
        Command::Copy,
        Command::Move,
        Command::Delete,
        Command::DeletePermanent,
        Command::ClipboardCopy,
        Command::ClipboardCut,
        Command::Paste,
        Command::CreateDir,
        Command::CreateFile,
        Command::Rename,
        Command::MassRename,
        Command::Properties,
        Command::CommandPalette,
        Command::KeySettings,
        Command::CleanParts,
        Command::TrashList,
        Command::LeftoverParts,
        Command::Recovery,
        Command::FindDuplicates,
        Command::DirSize,
        Command::SearchFiles,
        Command::SearchToPanel,
        Command::SearchSaveQuery,
        Command::SearchQueries,
        Command::MarkUpExtend,
        Command::MarkDownExtend,
        Command::MarkFirstExtend,
        Command::MarkLastExtend,
        Command::MenuOpen,
        Command::MenuFiles,
        Command::MenuMark,
        Command::MenuGo,
        Command::MenuShow,
        Command::MenuTabs,
        Command::MenuConfig,
        Command::MenuTools,
        Command::MenuOwn,
        Command::MenuHelp,
        Command::ContextMenu,
        Command::MenuClose,
        Command::Quit,
        Command::FindText,
        Command::ReplaceText,
        Command::GotoLine,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::ZoomReset,
        Command::ToggleWrap,
        Command::ToggleReadingMode,
        Command::CycleTextPaper,
        Command::EditorNew,
        Command::ToggleSearchRegex,
        Command::ToggleReplaceRegex,
        Command::CycleVerify,
        Command::DirSnapshot,
    ];

    /// Стабильный идентификатор для конфига, протокола и тестов.
    pub fn id(self) -> &'static str {
        match self {
            Command::CursorUp => "cursor_up",
            Command::CursorDown => "cursor_down",
            Command::CursorLeft => "cursor_left",
            Command::CursorRight => "cursor_right",
            Command::CursorFirst => "cursor_first",
            Command::CursorLast => "cursor_last",
            Command::PageUp => "page_up",
            Command::PageDown => "page_down",
            Command::Activate => "activate",
            Command::Leave => "leave",
            Command::HistoryBack => "history_back",
            Command::HistoryForward => "history_forward",
            Command::NewTab => "new_tab",
            Command::OpenTabHere => "open_tab_here",
            Command::OpenTabHereOther => "open_tab_here_other",
            Command::CloseTab => "close_tab",
            Command::ReopenTab => "reopen_tab",
            Command::CloseAllTabs => "close_all_tabs",
            Command::NextTab => "next_tab",
            Command::PrevTab => "prev_tab",
            Command::Refresh => "refresh",
            Command::SwitchPane => "switch_pane",
            Command::SwapPanes => "swap_panes",
            Command::SwapPanesAll => "swap_panes_all",
            Command::TargetEqualsSource => "target_equals_source",
            Command::ReverseSort => "reverse_sort",
            Command::OpenInLeft => "open_in_left",
            Command::CompareDirs => "compare_dirs",
            Command::CompareDirsRecursive => "compare_dirs_recursive",
            Command::CompareDirsHideSame => "compare_dirs_hide_same",
            Command::SaveSelectionFile => "save_selection_file",
            Command::SaveSelectionFileAnsi => "save_selection_file_ansi",
            Command::LoadSelectionFile => "load_selection_file",
            Command::LoadSelectionClipboard => "load_selection_clipboard",
            Command::ClipboardNames => "clipboard_names",
            Command::ClipboardNamesPaths => "clipboard_names_paths",
            Command::ClipboardNamesUnc => "clipboard_names_unc",
            Command::ClipboardSourcePath => "clipboard_source_path",
            Command::ClipboardTargetPath => "clipboard_target_path",
            Command::ColumnsSave => "columns_save",
            Command::ColumnsSaveAnsi => "columns_save_ansi",
            Command::ColumnsCopy => "columns_copy",
            Command::ColumnsCopyPaths => "columns_copy_paths",
            Command::ColumnsCopyUnc => "columns_copy_unc",
            Command::OpenTerminalHere => "open_terminal_here",
            Command::CommandLinePath => "command_line_path",
            Command::CommandLinePrev => "command_line_prev",
            Command::CommandLineNext => "command_line_next",
            Command::CommandLineClear => "command_line_clear",
            Command::CommandLineRun => "command_line_run",
            Command::CommandLineConsole => "command_line_console",

            Command::ActivateLeft => "activate_left",
            Command::ActivateRight => "activate_right",
            Command::PanelsStacked => "panels_stacked",
            Command::PanelsEqualSize => "panels_equal_size",
            Command::HideInactivePane => "hide_inactive_pane",
            Command::DirectoryTree => "directory_tree",
            Command::SyncDirs => "sync_dirs",
            Command::WatchDirs => "watch_dirs",
            Command::HistoryList => "history_list",
            Command::HistoryListAll => "history_list_all",
            Command::Favorites => "favorites",
            Command::NextDrive => "next_drive",
            Command::DrivesLeft => "drives_left",
            Command::DrivesRight => "drives_right",
            Command::PrevDrive => "prev_drive",
            Command::EditPath => "edit_path",
            Command::NavChains => "nav_chains",
            Command::LockTab => "lock_tab",
            Command::PartialLockTab => "partial_lock_tab",
            Command::NewTabBackground => "new_tab_background",
            Command::BranchSelected => "branch_selected",
            Command::FilterAll => "filter_all",
            Command::FilterPrograms => "filter_programs",
            Command::FilterImages => "filter_images",
            Command::FilterDialog => "filter_dialog",
            Command::ExcludeList => "exclude_list",
            Command::DirSizesAll => "dir_sizes_all",
            Command::OpenUnderCursor => "open_under_cursor",

            Command::OpenInRight => "open_in_right",
            Command::GoToOtherPane => "go_to_other_pane",
            Command::GoToRoot => "go_to_root",
            Command::ToggleHidden => "toggle_hidden",
            Command::SortByName => "sort_name",
            Command::SortByType => "sort_type",
            Command::SortByModified => "sort_modified",
            Command::SortBySize => "sort_size",
            Command::SortUnsorted => "sort_unsorted",
            Command::BranchView => "branch_view",
            Command::MarkSameName => "mark_same_name",
            Command::MarkSamePath => "mark_same_path",
            Command::UnmarkSamePath => "unmark_same_path",
            Command::UnmarkSameName => "unmark_same_name",
            Command::MarkSameNameExt => "mark_same_name_ext",
            Command::ViewBrief => "view_brief",
            Command::ViewDetailed => "view_detailed",
            Command::ViewThumbnails => "view_thumbnails",
            Command::ThumbsRefresh => "thumbs_refresh",
            Command::QuickView => "quick_view",
            Command::FilterMarked => "filter_marked",
            Command::MarkFiles => "mark_files",
            Command::UnmarkFiles => "unmark_files",
            Command::InvertFiles => "invert_files",
            Command::NextMarked => "next_marked",
            Command::PreviousMarked => "previous_marked",
            Command::SaveSelection => "save_selection",
            Command::RestoreSelection => "restore_selection",
            Command::CompareByContent => "compare_by_content",
            Command::ChecksumsCount => "checksums_count",
            Command::ChecksumsVerify => "checksums_verify",
            Command::SplitFile => "split_file",
            Command::JoinFiles => "join_files",
            Command::Attributes => "attributes",
            Command::Shortcut => "shortcut",
            Command::UnmarkSameNameExt => "unmark_same_name_ext",
            Command::FocusFilter => "focus_filter",
            Command::ClearFilter => "clear_filter",
            Command::ToggleMark => "toggle_mark",
            Command::ToggleMarkStay => "mark_stay",
            Command::MarkAll => "mark_all",
            Command::ClearMarks => "clear_marks",
            Command::InvertMarks => "invert_marks",
            Command::MarkMask => "mark_mask",
            Command::UnmarkMask => "unmark_mask",
            Command::MarkSameExtension => "mark_same_extension",
            Command::UnmarkSameExtension => "unmark_same_extension",
            Command::View => "view",
            Command::Edit => "edit",
            Command::ReloadViewer => "reload_viewer",
            Command::ToggleViewerAnsi => "toggle_viewer_ansi",
            Command::ToggleViewerRaw => "toggle_viewer_raw",
            Command::ReloadEditor => "reload_editor",
            Command::OverwriteEditor => "overwrite_editor",
            Command::ToggleReadOnly => "toggle_read_only",
            Command::ToggleLineEnding => "toggle_line_ending",
            Command::IgnoreExternalChange => "ignore_external_change",
            Command::Copy => "copy",
            Command::Move => "move",
            Command::Delete => "delete",
            Command::DeletePermanent => "delete_permanent",
            Command::ClipboardCopy => "clipboard_copy",
            Command::ClipboardCut => "clipboard_cut",
            Command::Paste => "paste",
            Command::CreateDir => "create_dir",
            Command::CreateFile => "create_file",
            Command::Rename => "rename",
            Command::MassRename => "mass_rename",
            Command::Properties => "properties",
            Command::CommandPalette => "command_palette",
            Command::KeySettings => "key_settings",
            Command::CleanParts => "clean_parts",
            Command::TrashList => "trash_list",
            Command::LeftoverParts => "leftover_parts",
            Command::Recovery => "recovery",
            Command::FindDuplicates => "find_duplicates",
            Command::DirSize => "dir_size",
            Command::SearchFiles => "search_files",
            Command::SearchToPanel => "search_to_panel",
            Command::SearchSaveQuery => "search_save_query",
            Command::SearchQueries => "search_queries",
            Command::MarkUpExtend => "mark_up_extend",
            Command::MarkDownExtend => "mark_down_extend",
            Command::MarkFirstExtend => "mark_first_extend",
            Command::MarkLastExtend => "mark_last_extend",
            Command::MenuOpen => "menu_open",
            Command::MenuFiles => "menu_files",
            Command::MenuMark => "menu_mark",
            Command::MenuGo => "menu_go",
            Command::MenuShow => "menu_show",
            Command::MenuTabs => "menu_tabs",
            Command::MenuConfig => "menu_config",
            Command::MenuTools => "menu_tools",
            Command::MenuOwn => "menu_own",
            Command::MenuHelp => "menu_help",
            Command::ContextMenu => "context_menu",
            Command::MenuClose => "menu_close",
            Command::Quit => "quit",
            Command::FindText => "find_text",
            Command::ReplaceText => "replace_text",
            Command::GotoLine => "goto_line",
            Command::ZoomIn => "zoom_in",
            Command::ZoomOut => "zoom_out",
            Command::ZoomReset => "zoom_reset",
            Command::ToggleWrap => "toggle_wrap",
            Command::ToggleReadingMode => "toggle_reading_mode",
            Command::CycleTextPaper => "cycle_text_paper",
            Command::EditorNew => "editor_new",
            Command::ToggleSearchRegex => "toggle_search_regex",
            Command::ToggleReplaceRegex => "toggle_replace_regex",
            Command::CycleVerify => "cycle_verify",
            Command::DirSnapshot => "dir_snapshot",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|command| command.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_round_trip() {
        let mut seen = HashSet::new();
        for command in Command::ALL {
            assert!(seen.insert(command.id()), "повтор id у {:?}", command);
            assert_eq!(Command::from_id(command.id()), Some(*command));
        }
        assert_eq!(seen.len(), Command::ALL.len());
    }
}
