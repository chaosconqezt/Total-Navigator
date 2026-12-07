//! `dispatch_command`: одна дверь для команд окна и протокола..

use super::*;

impl Shell {
    /// Одна дверь для команд окна и протокола. Здесь только то, что стоит **до** команд: открытое
    /// окно текста забирает навигацию (I20), — и выбор семьи; сами команды разложены по семьям ниже,
    /// чтобы каждая читалась отдельно.
    pub(crate) fn dispatch_command(&mut self, command: Command) -> Outcome {
        // Открытое окно текста забирает навигацию: стрелки и страницы листают файл,
        // а курсор панели стоит там, где его оставили (I20). Какое из двух окон —
        // Решает фокус (`state.text.focus`): раньше порядок был зашит как
        // «правка, потом просмотр», и стрелка при двух окнах всегда уходила правке.
        let order = match self.text_focus() {
            Some(tn_core::winmenu::WindowKind::Viewer) => [
                tn_core::winmenu::WindowKind::Viewer,
                tn_core::winmenu::WindowKind::Editor,
            ],
            _ => [
                tn_core::winmenu::WindowKind::Editor,
                tn_core::winmenu::WindowKind::Viewer,
            ],
        };
        for kind in order {
            if let Some(outcome) = self.text_window_command(kind, command) {
                return outcome;
            }
        }
        self.dispatch_panels_command(command)
    }

    /// Диспетчер главного окна панелей: без перехвата клавиш фоновых окон `F3`/`F4`.
    pub(crate) fn dispatch_panels_command(&mut self, command: Command) -> Outcome {
        let side = self.active;
        if let Some(outcome) = self.dispatch_panes(command, side) {
            return outcome;
        }
        if let Some(outcome) = self.dispatch_marks(command, side) {
            return outcome;
        }
        if let Some(outcome) = self.dispatch_lists(command, side) {
            return outcome;
        }
        if let Some(outcome) = self.dispatch_files(command, side) {
            return outcome;
        }
        if let Some(outcome) = self.dispatch_windows(command, side) {
            return outcome;
        }
        if let Some(outcome) = self.dispatch_system(command, side) {
            return outcome;
        }
        // Сюда попасть нельзя: семьи покрывают весь `Command`. Если попало —
        // значит, у новой команды нет руки, и это лучше видно, чем тихое «ok».
        Outcome::Error("unknown-command".to_string())
    }

    /// Навигация окна текста одной рукой: `Some` — клавиша была его, окно открыто.
    /// Одно правило на оба окна, чтобы порядок не расходился с фокусом.
    fn text_window_command(
        &mut self,
        kind: tn_core::winmenu::WindowKind,
        command: Command,
    ) -> Option<Outcome> {
        match kind {
            tn_core::winmenu::WindowKind::Editor => {
                if self.editor.is_none() {
                    return None;
                }
                let key = match command {
                    Command::CursorUp => Some("up"),
                    Command::CursorDown => Some("down"),
                    Command::PageUp => Some("pageup"),
                    Command::PageDown => Some("pagedown"),
                    Command::CursorFirst => Some("home"),
                    Command::CursorLast => Some("end"),
                    _ => None,
                };
                self.editor_press(key?)
            }
            tn_core::winmenu::WindowKind::Viewer => {
                if self.viewer.is_none() {
                    return None;
                }
                let page = self.text_rows_count(tn_core::winmenu::WindowKind::Viewer) as isize;
                match command {
                    Command::CursorUp => Some(self.viewer_scroll(-1)),
                    Command::CursorDown => Some(self.viewer_scroll(1)),
                    Command::PageUp => Some(self.viewer_scroll(-page)),
                    Command::PageDown => Some(self.viewer_scroll(page)),
                    Command::CursorFirst => Some(self.viewer_scroll(isize::MIN / 4)),
                    Command::CursorLast => Some(self.viewer_scroll(isize::MAX / 4)),
                    _ => None,
                }
            }
        }
    }

    /// Панель: курсор, вкладки, раскладка, вид и сортировка.
    fn dispatch_panes(&mut self, command: Command, side: Side) -> Option<Outcome> {
        if self.pane(side).tree_mode() {
            let outcome = match command {
                Command::CursorUp => self.tree_move(side, -1),
                Command::CursorDown => self.tree_move(side, 1),
                Command::PageUp => self.tree_move(side, -(self.window_rows as isize)),
                Command::PageDown => self.tree_move(side, self.window_rows as isize),
                Command::CursorFirst => self.tree_move(side, isize::MIN / 4),
                Command::CursorLast => self.tree_move(side, isize::MAX / 4),
                Command::CursorLeft => self.tree_horizontal(side, false),
                Command::CursorRight => self.tree_horizontal(side, true),
                Command::Activate => self.tree_activate(side),
                Command::Leave => self.leave_dir(side),
                _ => return None,
            };
            return Some(outcome);
        }
        let outcome = match command {
            // Сетка эскизов: стрелки идут по ячейкам, а не по строкам списка
            Command::CursorUp => self.cursor_step(side, -1),
            Command::CursorDown => self.cursor_step(side, 1),
            Command::PageUp => self.cursor_page(side, -1),
            Command::PageDown => self.cursor_page(side, 1),
            // Горизонтальные стрелки в списке — начало/конец списка, как Home/End.
            // В сетке эскизов это первая/последняя ячейка: индекс строки тот же.
            Command::CursorFirst | Command::CursorLeft => {
                self.pane_mut(side).set_cursor(0);
                Outcome::Done
            }
            Command::CursorLast | Command::CursorRight => {
                let last = self.pane(side).rows().len().saturating_sub(1);
                self.pane_mut(side).set_cursor(last);
                Outcome::Done
            }
            Command::Activate => {
                // Панель показывает список поиска: `Enter` уводит к файлу в настоящий каталог.
                if self.search_panel[side.index()].is_some() {
                    return Some(self.search_panel_activate(side));
                }
                let Some(entry) = self.pane(side).cursor_entry().cloned() else {
                    return Some(Outcome::Done);
                };
                match entry.kind() {
                    EntryKind::Parent => self.leave_dir(side),
                    EntryKind::Dir => self.navigate(side, entry.path()),
                    // `Enter` на файле — это `F3`, как в TC: просмотр, а не тишина.
                    EntryKind::File => self.open_view(),
                }
            }
            // Ветка — не каталог: первый `Backspace` из неё выходит, а не уезжает
            // в родительский каталог (иначе список прыгал бы в непонятное место).
            Command::BranchView => {
                self.branch[side.index()] = !self.branch[side.index()];
                let path = self.pane(side).location().to_path_buf();
                self.request_scan(side, &path, false, true);
                Outcome::Done
            }
            // Список поиска — тоже не каталог: первый `Backspace` выходит из него, а не уезжает
            // в родительский каталог корня поиска.
            Command::Leave if self.search_panel[side.index()].is_some() => {
                self.search_panel_close(side)
            }
            Command::Leave if self.branch[side.index()] => {
                self.branch[side.index()] = false;
                let path = self.pane(side).location().to_path_buf();
                self.request_scan(side, &path, false, true);
                Outcome::Done
            }
            Command::Leave => self.leave_dir(side),
            Command::HistoryBack | Command::HistoryForward => {
                self.remember_view(side);
                let target = if command == Command::HistoryBack {
                    self.pane_mut(side).history_back()
                } else {
                    self.pane_mut(side).history_forward()
                };
                match target {
                    Some(path) => match self.load(side, &path, false) {
                        Ok(()) => {
                            self.stats.navigations += 1;
                            Outcome::Done
                        }
                        Err(error) => {
                            self.stats.errors += 1;
                            Outcome::Error(error.wire())
                        }
                    },
                    None => Outcome::Done,
                }
            }
            Command::NewTab => {
                let path = self.pane(side).location().to_path_buf();
                self.tabs_mut(side).open(path.clone());
                match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(error.wire()),
                }
            }
            Command::OpenTabHere => self.open_tab_on(self.active),
            Command::OpenTabHereOther => self.open_tab_on(self.active.other()),
            Command::CloseTab => {
                if self.tabs_mut(side).close() {
                    Outcome::Done
                } else {
                    Outcome::Error("last-tab".to_string())
                }
            }
            Command::ReopenTab => match self.tabs_mut(side).reopen() {
                // Возвращённая вкладка читается так же, как новая: путь мог исчезнуть,
                // пока вкладка была закрыта, и об этом надо сказать.
                Some(path) => match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(error.wire()),
                },
                None => Outcome::Error("no-closed-tab".to_string()),
            },
            Command::NextTab => {
                self.tabs_mut(side).next();
                self.scan_active_tab_if_needed(side);
                Outcome::Done
            }
            Command::PrevTab => {
                self.tabs_mut(side).prev();
                self.scan_active_tab_if_needed(side);
                Outcome::Done
            }
            Command::Refresh => {
                // В списке попаданий «обновить» — перезапуск того же поиска
                // чтение каталога превратило бы панель в каталог, а она не он.
                if self.search_panel[side.index()].is_some() {
                    return Some(self.search_panel_refresh(side));
                }
                // Перечитывание не пишет в историю: путь тот же.
                let path = self.pane(side).location().to_path_buf();
                match self.load(side, &path, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => {
                        self.stats.errors += 1;
                        Outcome::Error(error.wire())
                    }
                }
            }
            Command::SwitchPane => {
                self.active = side.other();
                Outcome::Done
            }
            Command::SwapPanes => {
                // Меняются местами активные вкладки, а не панели целиком:
                // у каждой панели своя стопка вкладок, и «поменять панели»
                // в TC не переставляет историю соседней.
                std::mem::swap(self.left.active_mut(), self.right.active_mut());
                self.swap_side_state();
                Outcome::Done
            }
            Command::SwapPanesAll => {
                std::mem::swap(&mut self.left, &mut self.right);
                self.swap_side_state();
                Outcome::Done
            }
            Command::TargetEqualsSource => {
                let target = self.pane(self.active).location().to_path_buf();
                self.navigate(self.active.other(), &target)
            }
            Command::ReverseSort => {
                let mut spec = self.pane(side).sort();
                spec.ascending = !spec.ascending;
                self.pane_mut(side).set_sort(spec);
                self.remember_view(side);
                Outcome::Done
            }
            Command::OpenInLeft => self.open_cursor_dir_in(Side::Left),
            Command::OpenInRight => self.open_cursor_dir_in(Side::Right),
            Command::GoToOtherPane => {
                let target = self.pane(side.other()).location().to_path_buf();
                self.navigate(side, &target)
            }
            Command::GoToRoot => {
                let root = self
                    .pane(side)
                    .location()
                    .ancestors()
                    .last()
                    .map(Path::to_path_buf);
                match root {
                    Some(root) => self.navigate(side, &root),
                    None => Outcome::Done,
                }
            }
            Command::CloseAllTabs => {
                // Все, кроме активной: панель без вкладки — не состояние.
                let keep = self.pane(side).location().to_path_buf();
                *self.tabs_mut(side) = TabbedPane::new(&keep);
                match self.load(side, &keep, false) {
                    Ok(()) => Outcome::Done,
                    Err(error) => Outcome::Error(error.wire()),
                }
            }
            Command::ToggleHidden => {
                let show = !self.pane(side).show_hidden();
                self.pane_mut(side).set_show_hidden(show);
                Outcome::Done
            }
            Command::SortByName => self.sort(side, SortKey::Name),
            Command::SortByType => self.sort(side, SortKey::Extension),
            Command::SortByModified => self.sort(side, SortKey::Modified),
            Command::SortBySize => self.sort(side, SortKey::Size),
            Command::SortUnsorted => self.sort(side, SortKey::Unsorted),
            Command::ViewBrief => {
                self.pane_mut(side).set_view(tn_core::pane::ViewMode::Brief);
                Outcome::Done
            }
            Command::ViewDetailed => {
                self.pane_mut(side)
                    .set_view(tn_core::pane::ViewMode::Detailed);
                Outcome::Done
            }
            Command::ActivateLeft => {
                self.activate_side(Side::Left);
                Outcome::Done
            }
            Command::ActivateRight => {
                self.activate_side(Side::Right);
                Outcome::Done
            }
            Command::PanelsStacked => {
                self.layout.stacked = !self.layout.stacked;
                Outcome::Done
            }
            Command::ToggleReadingMode => self.toggle_reading_mode(),
            Command::CycleTextPaper => self.cycle_text_paper(),
            Command::PanelsEqualSize => {
                // «Одинаковые размеры» — это и флаг, и сама доля: без второго окно осталось бы
                // Прежним, а `state` говорил бы «поровну».
                self.layout.equal = true;
                self.layout.split = PANEL_SPLIT_EQUAL;
                Outcome::Done
            }
            Command::HideInactivePane => {
                self.layout.hide_inactive = !self.layout.hide_inactive;
                Outcome::Done
            }
            // Дерево каталогов: одна дверь на клавишу, пункт меню и протокол `tree`.
            Command::DirectoryTree => self.toggle_directory_tree(self.active),
            Command::SyncDirs => {
                self.sync_dirs = !self.sync_dirs;
                Outcome::Done
            }
            Command::WatchDirs => {
                self.watching = !self.watching;
                if self.watching {
                    for side in [Side::Left, Side::Right] {
                        let path = self.pane(side).location().to_path_buf();
                        self.watch_stamps[side.index()] = Some(DirStamp::take(&path));
                    }
                }
                Outcome::Done
            }
            Command::EditPath => {
                let current = self.pane(side).location().display().to_string();
                self.dialog_open(Dialog::path(&current))
            }
            Command::LockTab => {
                self.tabs_mut(side).toggle_lock(false);
                Outcome::Done
            }
            Command::PartialLockTab => {
                self.tabs_mut(side).toggle_lock(true);
                Outcome::Done
            }
            Command::NewTabBackground => {
                let path = self.pane(side).location().to_path_buf();
                self.tabs_mut(side).open_background(path);
                Outcome::Done
            }
            Command::BranchSelected => {
                let show = !self.branch_selected;
                self.branch_selected = show;
                self.set_branch_selected(side, show)
            }
            Command::RestoreSelection => self.restore_selection(),
            _ => return None,
        };
        Some(outcome)
    }

    /// Отметки: поставить, снять, инвертировать, перейти.
    fn dispatch_marks(&mut self, command: Command, side: Side) -> Option<Outcome> {
        let outcome = match command {
            Command::ToggleMark => {
                self.pane_mut(side).toggle_mark_at_cursor();
                self.advance_after_mark(side);
                Outcome::Done
            }
            Command::ToggleMarkStay => {
                // Пробел — «выделить и посчитать»: отметка ставится и курсор стоит на месте,
                // а у каталога сразу заводится задача счёта размера (у файла размер уже есть).
                self.pane_mut(side).toggle_mark_at_cursor();
                // `..` — тоже `is_dir()`, но размера у него не спрашивают: он не элемент панели.
                let counts = self
                    .pane(side)
                    .cursor_entry()
                    .map(|entry| entry.is_dir() && !entry.is_parent())
                    .unwrap_or(false);
                if counts {
                    self.dir_size_in(side)
                } else {
                    Outcome::Done
                }
            }
            Command::MarkAll => {
                self.pane_mut(side).mark_all();
                Outcome::Done
            }
            Command::ClearMarks => {
                self.pane_mut(side).clear_marks();
                Outcome::Done
            }
            Command::InvertMarks => {
                self.pane_mut(side).invert_marks();
                Outcome::Done
            }
            Command::MarkSameExtension => {
                self.pane_mut(side).mark_same_extension_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameExtension => {
                self.pane_mut(side).unmark_same_extension_as_cursor();
                Outcome::Done
            }
            Command::MarkSameName => {
                self.pane_mut(side).mark_same_name_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameName => {
                self.pane_mut(side).unmark_same_name_as_cursor();
                Outcome::Done
            }
            Command::MarkSameNameExt => {
                self.pane_mut(side).mark_same_name_and_extension_as_cursor();
                Outcome::Done
            }
            Command::UnmarkSameNameExt => {
                self.pane_mut(side)
                    .unmark_same_name_and_extension_as_cursor();
                Outcome::Done
            }
            Command::MarkSamePath => {
                self.pane_mut(side).mark_same_parent();
                Outcome::Done
            }
            Command::UnmarkSamePath => {
                self.pane_mut(side).unmark_same_parent();
                Outcome::Done
            }
            Command::FilterMarked => {
                let show = !self.pane(side).marked_only();
                self.pane_mut(side).set_marked_only(show);
                Outcome::Done
            }
            Command::MarkFiles => {
                self.pane_mut(side).mark_files();
                Outcome::Done
            }
            Command::UnmarkFiles => {
                self.pane_mut(side).unmark_files();
                Outcome::Done
            }
            Command::InvertFiles => {
                self.pane_mut(side).invert_files();
                Outcome::Done
            }
            Command::NextMarked => match self.pane_mut(side).next_marked() {
                Some(_) => Outcome::Done,
                None => Outcome::Error("nothing-marked".to_string()),
            },
            Command::PreviousMarked => match self.pane_mut(side).previous_marked() {
                Some(_) => Outcome::Done,
                None => Outcome::Error("nothing-marked".to_string()),
            },
            Command::MarkUpExtend => self.mark_extend(-1),
            Command::MarkDownExtend => self.mark_extend(1),
            Command::MarkFirstExtend => self.mark_extend_to(0),
            Command::MarkLastExtend => self.mark_extend_to_last(),
            Command::MarkMask => self.dialog_open(Dialog::mask(MaskAction::Mark)),
            Command::UnmarkMask => self.dialog_open(Dialog::mask(MaskAction::Unmark)),
            _ => return None,
        };
        Some(outcome)
    }

    /// Списки и переходы: история, диски, избранное, фильтры, поиск.
    fn dispatch_lists(&mut self, command: Command, side: Side) -> Option<Outcome> {
        let outcome = match command {
            Command::HistoryList => self.open_history(false),
            Command::HistoryListAll => self.open_history(true),
            Command::Favorites => self.open_favorites(),
            Command::DrivesLeft => self.open_drives(Side::Left),
            Command::DrivesRight => self.open_drives(Side::Right),
            Command::NextDrive => self.switch_drive(true),
            Command::PrevDrive => self.switch_drive(false),
            Command::NavChains => self.open_chains(),
            Command::FilterAll => self.filter_preset(""),
            Command::FilterPrograms => self.filter_preset(FILTER_PROGRAMS),
            Command::FilterImages => self.filter_preset(FILTER_IMAGES),
            Command::FilterDialog => self.dialog_open(Dialog::filter(self.pane(side).filter())),
            Command::ExcludeList => {
                let show = !self.exclude_list;
                self.exclude_list = show;
                let masks: Vec<String> = if show {
                    EXCLUDE_MASKS.iter().map(|mask| mask.to_string()).collect()
                } else {
                    Vec::new()
                };
                self.left.active_mut().set_excludes(masks.clone());
                self.right.active_mut().set_excludes(masks);
                Outcome::Done
            }
            Command::OpenUnderCursor => {
                let entry = self.pane(side).cursor_entry().cloned();
                match entry {
                    Some(entry) if entry.is_dir() => self.press("enter"),
                    Some(entry) => Outcome::Error(format!("not-an-archive: {}", entry.display())),
                    None => Outcome::Error("empty-pane".to_string()),
                }
            }
            Command::SearchFiles => self.search_open(),
            Command::SearchToPanel => self.search_to_panel(),
            Command::SearchSaveQuery => self.search_save_query(),
            Command::SearchQueries => self.search_queries(),
            // Режим шаблона формы поиска — из окна: дверь `search regex on|off`
            // была первой, а окно переключить не могло. Режим живёт в `search.regex`, и
            // следующий `Alt+F7` показывает его четвёртым полем формы.
            Command::ToggleSearchRegex => self.search_regex("toggle"),
            Command::ClearFilter => {
                // `Esc` в списке поиска закрывает список: ближнее — то, что показано на панели.
                if self.search_panel[side.index()].is_some() {
                    return Some(self.search_panel_close(side));
                }
                let had_filter = !self.pane(side).filter().is_empty();
                self.pane_mut(side).set_filter(String::new());
                // `Esc`, которому больше нечего снимать, останавливает поиск —
                // так же прерывает обход Total Commander. Если фильтр был, первый
                // `Esc` занят им: порядок «сначала ближнее» (I20).
                if !had_filter && self.search.job.is_some() {
                    let _ = self.search_cancel();
                }
                Outcome::Done
            }
            // Быстрый фильтр — диалог, а не отдельный режим ввода: тогда приоритет
            // ввода и порядок `Esc` одни для всего (`INVARIANTS.md` I20).
            Command::FocusFilter => {
                let initial = self.pane(side).filter().to_string();
                self.dialog_open(Dialog::filter(&initial))
            }
            _ => return None,
        };
        Some(outcome)
    }

    /// Файлы: операции, буфер обмена, колонки, суммы, свойства, командная строка.
    fn dispatch_files(&mut self, command: Command, side: Side) -> Option<Outcome> {
        let outcome = match command {
            Command::DirSizesAll => self.enqueue_all_sizes(),
            Command::CompareDirs => self.compare_directories(false, false),
            Command::CompareDirsRecursive => self.compare_directories(true, false),
            Command::CompareDirsHideSame => self.compare_directories(false, true),
            Command::SaveSelectionFile => self.save_selection_file(false),
            Command::SaveSelectionFileAnsi => self.save_selection_file(true),
            // Системный буфер (`Инструменты`, десять пунктов TC). Внутренний
            // буфер файловых операций не трогается — это разные вещи.
            Command::ClipboardNames => self.clipboard_text(TextKind::Names),
            Command::ClipboardNamesPaths => self.clipboard_text(TextKind::Paths),
            Command::ClipboardNamesUnc => self.clipboard_text(TextKind::Unc),
            Command::ClipboardSourcePath => self.clipboard_dir(true),
            Command::ClipboardTargetPath => self.clipboard_dir(false),
            Command::ColumnsSave => self.columns_save(false),
            Command::ColumnsSaveAnsi => self.columns_save(true),
            Command::ColumnsCopy => self.clipboard_columns(TextKind::Names),
            Command::ColumnsCopyPaths => self.clipboard_columns(TextKind::Paths),
            Command::ColumnsCopyUnc => self.clipboard_columns(TextKind::Unc),
            Command::OpenTerminalHere => self.open_terminal_here(),
            Command::LoadSelectionFile => self.load_selection_file(),
            Command::LoadSelectionClipboard => self.load_selection_from_clipboard(),
            Command::CommandLinePath => self.command_line_take_path(),
            Command::CommandLinePrev => self.command_line_step(-1),
            Command::CommandLineNext => self.command_line_step(1),
            Command::CommandLineClear => {
                self.command_line.clear();
                Outcome::Done
            }
            Command::CommandLineRun | Command::CommandLineConsole => self.command_line_exec(),
            Command::SaveSelection => self.save_selection(),
            Command::CompareByContent => self.compare_by_content(),
            Command::ChecksumsCount => self.checksums_count(),
            Command::ChecksumsVerify => self.checksums_verify(),
            Command::SplitFile => self.ask_split(),
            Command::JoinFiles => self.join_parts_here(),
            // «Атрибуты» и «Свойства» — одно окно: отдельного диалога правки
            // атрибутов нет (`UI.md` §6). Дверь осталась ради меню и привычки TC.
            Command::Attributes => self.show_properties(),
            Command::Shortcut => self.ask_shortcut(),
            Command::CleanParts => self.clean_parts(),
            // четыре экрана, у которых была только дверь протокола.
            Command::TrashList => self.open_trash_list(),
            Command::LeftoverParts => self.open_leftover_parts(),
            Command::Recovery => self.open_recovery(),
            Command::FindDuplicates => self.open_duplicates(),
            // Снимок каталога: из окна не было ни одной двери — теперь одна
            // клавиша делает то же, что `snapshot take`, а следующим нажатием `snapshot compare`.
            Command::DirSnapshot => self.dir_snapshot(),
            // Проверка копии: режим двигается по кругу той же дорогой,
            // что дверь `verify` — через `set_verify`, который пишет и в оболочку, и в очередь.
            Command::CycleVerify => self.cycle_verify(),
            Command::ClipboardCopy => self.clipboard_set(false),
            Command::ClipboardCut => self.clipboard_set(true),
            Command::Paste => self.ask_paste(),
            Command::CreateDir => self.dialog_open(Dialog::name(NameAction::CreateDir, "")),
            Command::CreateFile => self.dialog_open(Dialog::name(NameAction::CreateFile, "")),
            Command::Rename => {
                let entry = self
                    .pane(side)
                    .cursor_entry()
                    .filter(|entry| entry.kind() != EntryKind::Parent)
                    .cloned();
                match entry {
                    None => Outcome::Error("nothing-selected".to_string()),
                    Some(entry) => match ops::snapshot(entry.path()) {
                        Err(error) => Outcome::Error(error.wire()),
                        Ok(shot) => {
                            self.rename_target = Some(shot);
                            self.dialog_open(Dialog::name(
                                NameAction::Rename,
                                &entry.display().to_string(),
                            ))
                        }
                    },
                }
            }
            Command::Delete => self.ask_delete(ConfirmAction::TrashDelete),
            Command::DeletePermanent => self.ask_delete(ConfirmAction::PermanentDelete),
            Command::DirSize => self.dir_size(),
            Command::Properties => self.show_properties(),
            Command::MassRename => self.open_mass_rename(),
            Command::Copy => self.ask_transfer(false),
            Command::Move => self.ask_transfer(true),
            _ => return None,
        };
        Some(outcome)
    }

    /// Окна: меню, палитра, клавиши, просмотр `F3`, правка `F4`, масштаб.
    fn dispatch_windows(&mut self, command: Command, _side: Side) -> Option<Outcome> {
        let outcome = match command {
            Command::ViewThumbnails => self.view_thumbnails(),
            Command::ThumbsRefresh => self.thumbs_refresh(),
            Command::QuickView => self.quick_toggle(),
            Command::MenuOpen => self.menu_open(),
            // Alt-мнемоники: раздел ищется по имени (`menu::SECTIONS`), поэтому
            // перестановка разделов не ломает клавиши.
            Command::MenuFiles => self.menu_open_section("files"),
            Command::MenuMark => self.menu_open_section("mark"),
            Command::MenuGo => self.menu_open_section("go"),
            Command::MenuShow => self.menu_open_section("show"),
            Command::MenuTabs => self.menu_open_section("tabs"),
            Command::MenuConfig => self.menu_open_section("tools"),
            Command::MenuTools => self.menu_open_section("tools_menu"),
            Command::MenuOwn => self.menu_open_section("own"),
            Command::MenuHelp => self.menu_open_section("help"),
            Command::ContextMenu => self.menu_open_context(),
            Command::KeySettings => self.keys_open(),
            Command::MenuClose => self.menu_close(),
            Command::CommandPalette => self.palette_open(),
            Command::View => self.open_view(),
            Command::ReloadViewer => self.viewer_reload(),
            Command::ToggleViewerAnsi => self.viewer_toggle_ansi(),
            Command::ToggleViewerRaw => self.viewer_toggle_raw(),
            Command::Edit => self.open_edit(),
            Command::ReloadEditor => self.editor_reload(),
            Command::OverwriteEditor => self.editor_overwrite(),
            Command::ToggleReadOnly => self.editor_toggle_read_only(),
            Command::ToggleLineEnding => self.editor_toggle_line_ending(),
            Command::IgnoreExternalChange => self.editor_ignore_external_change(),
            // Текст в окнах `F3`/`F4`: поиск, замена, переход к строке, кегль и
            // перенос. Одна дверь на клавишу, окно и протокол.
            Command::FindText => self.open_find(),
            Command::ReplaceText => self.open_replace(),
            Command::GotoLine => self.open_goto_line(),
            Command::ZoomIn => self.zoom_by(1),
            Command::ZoomOut => self.zoom_by(-1),
            Command::ZoomReset => self.zoom_reset(),
            Command::ToggleWrap => self.wrap_toggle(),
            Command::EditorNew => self.editor_new(),
            // Режим окна замены — из окна правки: дверь `edit replace-regex` была
            // первой, а окно переключателя не имело. Следующий `Ctrl+Shift+F` откроет форму
            // с полем «Выражение» — тем же, что у двери.
            Command::ToggleReplaceRegex => self.editor_replace_regex_mode("toggle"),
            _ => return None,
        };
        Some(outcome)
    }

    /// Системное: выход и то, что осталось вне семей.
    fn dispatch_system(&mut self, command: Command, _side: Side) -> Option<Outcome> {
        let outcome = match command {
            Command::Quit => {
                self.quit = true;
                Outcome::Quit
            }
            _ => return None,
        };
        Some(outcome)
    }

    /// После `Insert` курсор уходит на строку ниже, как в TC: иначе отметку не видно. Движение **не**
    /// сбрасывает якорь диапазона — связка `Insert` → `Shift+↓` отмечает от только что отмеченной.
    pub(crate) fn advance_after_mark(&mut self, side: Side) {
        self.pane_mut(side).move_cursor_keep_anchor(1);
    }

    /// `Shift+↑/↓`: отметить диапазон от прошлой отметки до новой строки.
    /// Обратный ход с `Shift` снимает обратно до снимка на якоре, поэтому
    /// пустой итог — не ошибка: человек просто вернулся, откуда начал.
    pub(crate) fn mark_extend(&mut self, delta: isize) -> Outcome {
        let side = self.active;
        self.pane_mut(side).extend_marks(delta);
        Outcome::Done
    }

    /// `Shift+←`/`Shift+Home`: диапазон от якоря до первой строки.
    pub(crate) fn mark_extend_to(&mut self, row: usize) -> Outcome {
        let side = self.active;
        self.pane_mut(side).extend_marks_to(row);
        Outcome::Done
    }

    /// `Shift+→`/`Shift+End`: диапазон от якоря до последней строки.
    pub(crate) fn mark_extend_to_last(&mut self) -> Outcome {
        let side = self.active;
        let last = self.pane(side).rows().len().saturating_sub(1);
        self.pane_mut(side).extend_marks_to(last);
        Outcome::Done
    }

    /// `space`: сколько весит каталог под курсором. Считает поток задач (`I24`), а не интерфейс: обход
    /// большого дерева — это секунды. У файла размер уже известен, спрашивать нечего.
    pub fn dir_size(&mut self) -> Outcome {
        let side = self.active;
        self.dir_size_in(side)
    }

    /// Счёт размера строки под курсором **заданной** панели: `Space` считает размер
    /// в той панели, где стоит его курсор, а не в активной «по совпадению».
    fn dir_size_in(&mut self, side: Side) -> Outcome {
        let Some(entry) = self.pane(side).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == tn_core::entry::EntryKind::Parent {
            return Outcome::Error("nothing-selected".to_string());
        }
        let path = entry.path().to_path_buf();
        if !entry.is_dir() {
            // У файла размер известен сразу и он полон: снимаем возможную старую
            // Пометку «посчитан не целиком» от прошлого счёта каталога.
            self.measured_partial.remove(&path);
            self.measured.insert(path, entry.size());
            return Outcome::Done;
        }
        // Новый счёт начинается с чистого листа: старая пометка «неполон» относится к
        // прошлому числу, и оставлять её на новом значило бы пугать без причины.
        self.measured_partial.remove(&path);
        self.measuring = Some(path.clone());
        let id = self.jobs.enqueue_measure(path);
        Outcome::Queued(id)
    }

    /// Сколько строк панели помещается в окне. Фронтенд сообщает это числом
    /// перед отрисовкой: модель не имеет права угадывать высоту окна.
    pub fn set_window_rows(&mut self, rows: usize) {
        let rows = rows.clamp(1, 500);
        if rows == self.window_rows {
            return;
        }
        self.window_rows = rows;
        for side in [Side::Left, Side::Right] {
            self.pane_mut(side).ensure_visible(rows);
        }
    }
    /// Перенести состояние, принадлежащее панелям, вместе с их содержимым.
    fn swap_side_state(&mut self) {
        self.scan_epoch.swap(0, 1);
        self.staged_entries.swap(0, 1);
        self.staged_cursor.swap(0, 1);
        self.branch.swap(0, 1);
        self.branch_jobs.swap(0, 1);
        self.branch_failed.swap(0, 1);
        self.scan_failed.swap(0, 1);
        self.watch_stamps.swap(0, 1);
        self.search_panel.swap(0, 1);
        for pending in &mut self.pending_scans {
            pending.side = pending.side.other();
        }
    }

    /// Вопрос об удалении: снимки снимаются **сейчас**, пока человек смотрит на панель, и едут вместе
    /// с вопросом — ответ относится к тем же элементам, а не к тому, что окажется по пути.
    fn ask_delete(&mut self, action: ConfirmAction) -> Outcome {
        let paths = self.selection(self.active);
        if paths.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let targets = match super::tools::confirm_all(&paths) {
            Ok(targets) => targets,
            Err(error) => return Outcome::Error(error.wire()),
        };
        if action == ConfirmAction::TrashDelete {
            // `F8` спрашивает **всегда**: отправка в корзину — операция
            // над данными, и до «да» человек должен видеть, **что** уносит. Корзина проверяется
            // до вопроса: её отказ — это второй вопрос (окончательное удаление), а не молчание
            // и не удаление без спроса.
            let available = match self.trash_roots() {
                Ok(roots) => tn_fs::trashbin::availability_in(&roots, &paths),
                Err(error) => Err(error),
            };
            let names = selection_names(&paths);
            self.pending_delete = Some(targets);
            let outcome = match available {
                // Корзина есть — обычный вопрос об удалении; файл уходит только по «да».
                Ok(()) => self.dialog_open(Dialog::confirm(action, &names)),
                // Корзины нет — вопрос объясняет причину и предлагает окончательное удаление
                // (`FS-SAFETY.md`): молча стирать нельзя.
                Err(error) => {
                    self.dialog_open(Dialog::delete_without_trash(&names, &error.to_string()))
                }
            };
            return outcome;
        }
        let names = selection_names(&paths);
        self.pending_delete = Some(targets);
        let outcome = self.dialog_open(Dialog::confirm(action, &names));
        outcome
    }
}

/// Полные пути выбранных элементов для вопроса об удалении: вопрос говорит,
/// что именно уходит (и куда — см. подпись корзины/окончательного удаления),
/// а не только имя файла, которое может повторяться в разных каталогах.
fn selection_names(sources: &[PathBuf]) -> Vec<String> {
    sources
        .iter()
        .map(|path| path.display().to_string())
        .collect()
}
