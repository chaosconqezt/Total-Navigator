//! Клавиши: роутер по слоям — диалог, меню, палитра, глобальные. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    /// Нажатие в конкретном окне: окно `F3` и окно `F4` не перебивают друг друга.
    /// Фиксированный порядок `press` (правка, потом просмотр) верен для TUI, где фокус не бывает «в
    /// просмотре», но не для двух окон GPUI: `n` в окне просмотра правило бы буфер правки под ним.
    /// Диалоги, меню, палитра и настройка клавиш принадлежат оболочке, поэтому забирают клавишу и здесь.
    pub fn press_in(&mut self, kind: tn_core::winmenu::WindowKind, text: &str) -> Outcome {
        // Клавиша, назвавшая окно, оставляет фокус там: `state.text.focus` не гадает,
        // куда уйдёт следующая.
        let open = match kind {
            tn_core::winmenu::WindowKind::Viewer => self.viewer.is_some(),
            tn_core::winmenu::WindowKind::Editor => self.editor.is_some(),
        };
        if open {
            self.set_text_focus(Some(kind));
        }
        self.with_dialog_owner(DialogOwner::Window(kind), |this| {
            if let Some(outcome) = this.press_over_windows(text, false) {
                return outcome;
            }
            let handled = match kind {
                tn_core::winmenu::WindowKind::Editor if this.editor.is_some() => this
                    .press_in_window_menu_of(kind, text)
                    .or_else(|| this.editor_press(text)),
                tn_core::winmenu::WindowKind::Viewer if this.viewer.is_some() => this
                    .press_in_window_menu_of(kind, text)
                    .or_else(|| this.press_in_viewer(text)),
                _ => None,
            };
            if let Some(outcome) = handled {
                return outcome;
            }
            this.press_global(text)
        })
    }

    /// Нажатие в главном окне GUI: не проваливается в фоновые окна `F3`/`F4`.
    pub fn press_main(&mut self, text: &str) -> Outcome {
        self.with_dialog_owner(DialogOwner::Main, |this| {
            if let Some(outcome) = this.press_over_windows(text, true) {
                return outcome;
            }
            this.press_global_main(text)
        })
    }

    /// Слои над окнами: диалог, настройка клавиш, меню, палитра — по порядку.
    pub(crate) fn press_over_windows(&mut self, text: &str, main: bool) -> Option<Outcome> {
        if self.dialog_blocks() {
            // Модальный слой забирает и неизвестные клавиши: иначе Delete/F5/F6
            // с открытым списком управляли файлами скрытой панели.
            return Some(
                self.press_in_dialog(text)
                    .unwrap_or_else(|| Outcome::Error("dialog-open".to_string())),
            );
        }
        if self.keys.is_some() {
            return Some(self.press_in_keys(text).unwrap_or(Outcome::Done));
        }
        if self.menu.is_some() {
            return Some(self.press_in_menu(text, main).unwrap_or(Outcome::Done));
        }
        if self.palette.is_some() {
            return Some(self.press_in_palette(text).unwrap_or(Outcome::Done));
        }
        None
    }

    pub(crate) fn press_in_dialog(&mut self, text: &str) -> Option<Outcome> {
        let has_input = self.dialog().map(Dialog::has_input).unwrap_or(false);
        let is_form = self.dialog().map(Dialog::is_form).unwrap_or(false);
        let is_pick = self.dialog()
            .map(|dialog| {
                matches!(
                    dialog.kind,
                    tn_core::dialog::DialogKind::Pick | tn_core::dialog::DialogKind::Outline
                )
            })
            .unwrap_or(false);
        // Список сравнения: строки с отметками, как свойства, но без дат.
        let is_compare = self.dialog()
            .map(|dialog| {
                dialog.kind == tn_core::dialog::DialogKind::CompareTransfer
                    && dialog.has_compare_lines()
            })
            .unwrap_or(false);
        // Карточка свойств: таблица строк, а не поле и не кнопки.
        let is_properties = self.dialog()
            .map(|dialog| dialog.kind == DialogKind::Properties && dialog.has_rows())
            .unwrap_or(false);
        let is_date_row = is_properties
            && self.dialog()
                .and_then(|dialog| dialog.rows().get(dialog.row_cursor()))
                .is_some_and(tn_core::dialog::CheckRow::is_date);
        let date_needs_space = is_date_row
            && self.dialog()
                .and_then(|dialog| dialog.rows().get(dialog.row_cursor()))
                .and_then(tn_core::dialog::CheckRow::date_text)
                .is_some_and(|date| !date.is_empty() && !date.contains(' ') && date.len() < 16);
        let has_changes = self.dialog()
            .map(|dialog| dialog.dirty())
            .unwrap_or(false);
        // Переименование: второй `Shift+F6` не открывает диалог заново, а прыгает выделением.
        // Список сохранённых запросов: `Delete` и `Shift+F6` здесь про запросы, а не про файлы
        // панели. Иначе клавиша ушла бы в общий диспетчер и тронула файлы под списком.
        let is_queries = self.dialogs.last().is_some_and(|slot| {
            matches!(
                slot.pending,
                PendingAction::Pick(Some(crate::PickAction::SavedQuery))
            ) && slot.dialog.kind == tn_core::dialog::DialogKind::Pick
        });
        let is_rename = self.dialog().is_some_and(|dialog| {
            dialog.kind == DialogKind::Name(tn_core::dialog::NameAction::Rename)
        });
        match text {
            // Список выбора: стрелки ходят по строкам, а не по кнопкам.
            "up" if is_pick => Some(self.dialog_pick_step(-1)),
            "down" if is_pick => Some(self.dialog_pick_step(1)),
            // Цифра в списке (история `Alt+↓`, избранное, цепочки) — сразу
            // переход на эту строку, как в TC. Номер видно и в протоколе, и в окне.
            _ if is_pick && is_digit_key(text) => Some(self.dialog_pick_number(text)),
            // Свойства: стрелки по строкам, `Space` — галочка или пробел между датой и временем.
            // `Enter` нажимает «Применить» только когда есть что применять: у недоступной кнопки
            // нажатие ничего не делает (`UI.md` §4), и окно остаётся открытым.
            "up" if is_properties => Some(self.dialog_row_step(-1)),
            "down" if is_properties => Some(self.dialog_row_step(1)),
            "space" if date_needs_space => {
                if let Some(dialog) = self.dialog_mut() {
                    dialog.append_row_date(' ');
                }
                Some(Outcome::Done)
            }
            "space" if is_properties => Some(self.dialog_toggle_row()),
            "up" if is_compare => Some(self.dialog_row_step(-1)),
            "down" if is_compare => Some(self.dialog_row_step(1)),
            "space" if is_compare => Some(self.dialog_toggle_row()),
            "backspace" if is_date_row => {
                if let Some(dialog) = self.dialog_mut() {
                    dialog.backspace_row_date();
                }
                Some(Outcome::Done)
            }
            "ctrl-a" | "ctrl-shift-a" if is_date_row => {
                if let Some(dialog) = self.dialog_mut() {
                    dialog.clear_row_date();
                }
                Some(Outcome::Done)
            }
            "enter" if is_properties && !has_changes => Some(Outcome::Done),
            // Переименование: `Shift+F6` при открытом окне переключает выделение
            // «основа ↔ всё имя». Диалог забирает клавишу сам (I20) — до панели она не доходит.
            "shift-f6" if is_rename => Some(self.dialog_toggle_rename_selection()),
            // Запрос — не файл: удаление без подтверждения, переименование — только имени.
            "delete" | "del" | "f8" if is_queries => Some(self.saved_query_delete()),
            "f6" | "shift-f6" if is_queries => Some(self.saved_query_rename()),
            "escape" => Some(self.dialog_cancel()),
            "enter" => Some(self.dialog_accept()),
            // В свойствах `Tab` ходит по строкам таблицы: кнопок две, и доскакать
            // до них, чтобы вернуться на строку, — лишний круг.
            "tab" if is_properties => Some(self.dialog_row_step(1)),
            "shift-tab" if is_properties => Some(self.dialog_row_step(-1)),
            "tab" if is_compare => Some(self.dialog_row_step(1)),
            "shift-tab" if is_compare => Some(self.dialog_row_step(-1)),
            // У формы `Tab` идёт по полям правила, а не по кнопкам: кнопок две,
            // и добежавшая до них каретка «Ок» вместо «Заменить» — частая опечатка.
            "tab" if is_form => Some(self.dialog_step_field(1)),
            "shift-tab" | "up" if is_form => Some(self.dialog_step_field(-1)),
            "down" if is_form => Some(self.dialog_step_field(1)),
            "tab" | "down" if !has_input => Some(self.dialog_move_choice(1)),
            // Диалог с полем (`переименование`, `фильтр`, `путь`) — не форма и не карточка:
            // раньше `Tab` здесь молча глох (`None` → `Outcome::Done`), и человек не мог
            // Уйти с поля на кнопки, не отпуская мышь. Круг: поле → «Ок» →
            // «Отмена» → поле. У формы свой `Tab` выше, у карточки свой.
            "tab" | "shift-tab" if has_input => {
                Some(self.dialog_move_choice(if text == "tab" { 1 } else { -1 }))
            }
            "up" if !has_input => Some(self.dialog_move_choice(-1)),
            "right" if !has_input && !is_pick && !is_properties && !is_compare => Some(self.dialog_move_choice(1)),
            "left" if !has_input && !is_pick && !is_properties && !is_compare => Some(self.dialog_move_choice(-1)),
            "backspace" if has_input => Some(self.dialog_backspace()),
            // В поле стрелки двигают каретку, а не курсор в панели: открытый диалог
            // забирает ввод целиком (I20).
            "left" if has_input => Some(self.dialog_move_caret(true)),
            "right" if has_input => Some(self.dialog_move_caret(false)),
            // В поле `Ctrl+A` — это «выделить всё», а не «отметить всё» в панели.
            "ctrl-a" | "ctrl-shift-a" if has_input => Some(self.dialog_select_all()),
            other => {
                if is_date_row {
                    match other {
                        "-" | "num-" => {
                            if let Some(dialog) = self.dialog_mut() {
                                dialog.append_row_date('-');
                            }
                            return Some(Outcome::Done);
                        }
                        ":" | "shift-:" | "shift-;" => {
                            if let Some(dialog) = self.dialog_mut() {
                                dialog.append_row_date(':');
                            }
                            return Some(Outcome::Done);
                        }
                        _ => {}
                    }
                }
                if has_input {
                    match other {
                        "-" | "num-" => return Some(self.dialog_type("-")),
                        "+" | "num+" => return Some(self.dialog_type("+")),
                        "*" | "num*" => return Some(self.dialog_type("*")),
                        "/" | "num/" => return Some(self.dialog_type("/")),
                        ":" | "shift-:" => return Some(self.dialog_type(":")),
                        _ => {}
                    }
                }
                let chord = Chord::parse(other)?;
                match chord.key {
                    tn_core::keys::Key::Char(ch)
                        if is_date_row
                            && !chord.ctrl
                            && !chord.alt
                            && (ch.is_ascii_digit() || matches!(ch, '-' | ':')) =>
                    {
                        if let Some(dialog) = self.dialog_mut() {
                            dialog.append_row_date(ch);
                        }
                        Some(Outcome::Done)
                    }
                    tn_core::keys::Key::Char(ch)
                        if has_input
                            && !chord.ctrl
                            && !chord.alt
                            && (ch.is_alphanumeric() || " ._-*?;".contains(ch)) =>
                    {
                        let typed = if chord.shift {
                            ch.to_uppercase().to_string()
                        } else {
                            ch.to_string()
                        };
                        Some(self.dialog_type(&typed))
                    }
                    _ => None,
                }
            }
        }
    }

    /// Выделение в поле переименования: основа ↔ всё имя (`Shift+F6`).
    fn dialog_toggle_rename_selection(&mut self) -> Outcome {
        let Some(dialog) = self.dialog_mut() else {
            return Outcome::Error("no-dialog".to_string());
        };
        if dialog.toggle_rename_selection() {
            Outcome::Done
        } else {
            Outcome::Error("no-rename".to_string())
        }
    }

    /// Клавиши в экране настроек: стрелки листают список, `Enter` ждёт новую
    /// клавишу, `Delete` возвращает дефолт. В режиме ожидания первое же нажатие
    /// становится привязкой — включая `F5`, поэтому экран и забирает ввод целиком.
    pub(crate) fn press_in_keys(&mut self, text: &str) -> Option<Outcome> {
        let capturing = self
            .keys
            .as_ref()
            .map(|screen| screen.capturing)
            .unwrap_or(false);
        if capturing {
            return Some(match text {
                "escape" => self.keys_cancel_capture(),
                _ => self.keys_bind(text),
            });
        }
        match text {
            "up" => Some(self.keys_move(-1)),
            "down" => Some(self.keys_move(1)),
            "enter" => Some(self.keys_capture()),
            "delete" => Some(self.keys_reset()),
            "escape" | "f10" => Some(self.keys_close()),
            _ => None,
        }
    }

    pub(crate) fn press_in_menu(&mut self, text: &str, main: bool) -> Option<Outcome> {
        match text {
            "up" => Some(self.menu_move(-1)),
            "down" => Some(self.menu_move(1)),
            "left" => Some(self.menu_left()),
            "right" => Some(self.menu_right()),
            "enter" if main => Some(self.menu_run_main()),
            "enter" => Some(self.menu_run()),
            "escape" => Some(self.menu_escape()),
            "f10" => Some(self.menu_close()),
            _ => None,
        }
    }

    pub(crate) fn press_in_palette(&mut self, text: &str) -> Option<Outcome> {
        let outcome = match text {
            "escape" => {
                self.palette = None;
                Outcome::Done
            }
            "enter" => return Some(self.palette_run()),
            "backspace" => {
                if let Some(palette) = self.palette.as_mut() {
                    palette.query.pop();
                }
                Outcome::Done
            }
            other => match Chord::parse(other).map(|chord| chord.key) {
                Some(tn_core::keys::Key::Char(ch)) if ch.is_alphanumeric() || ch == ' ' => {
                    if let Some(palette) = self.palette.as_mut() {
                        palette.query.push(ch.to_lowercase().next().unwrap_or(ch));
                    }
                    Outcome::Done
                }
                _ => return None,
            },
        };
        Some(outcome)
    }

    pub(crate) fn press_global(&mut self, text: &str) -> Outcome {
        // Тот же `Esc`-стоп, что в главном окне: сюда доходит только когда окно
        // текста клавишу не забрало себе.
        if (text.eq_ignore_ascii_case("escape") || text.eq_ignore_ascii_case("esc"))
            && self.pane(self.active).filter().is_empty()
            && let Some(job) = self.current_job()
        {
            return self.cancel_job(job.id);
        }
        if text.eq_ignore_ascii_case("alt-f10") || text.eq_ignore_ascii_case("alt+f10") {
            if self.editor.is_some() || self.viewer.is_some() {
                self.stats.errors += 1;
                return Outcome::Error("window-open: tree".to_string());
            }
            return self.toggle_directory_tree(self.active);
        }
        let Some(chord) = Chord::parse(text) else {
            self.stats.errors += 1;
            return Outcome::Error(format!("unknown-key: {text}"));
        };
        match self.map.command_for(&chord) {
            Some(command) => {
                // Пока открыто окно текста, клавиша не командует панелью под ним: `F7` в блокноте открывал «Новый
                // каталог» для панели, которую человек не видит (аудит 93, находка I). Список разрешённого —
                // данными, в `winmenu`.
                let text_window = self.editor.is_some() || self.viewer.is_some();
                if text_window && !tn_core::winmenu::command_allowed_under_text_window(command) {
                    self.stats.errors += 1;
                    return Outcome::Error(format!("window-open: {}", command.id()));
                }
                self.dispatch(command)
            }
            None => {
                self.stats.errors += 1;
                Outcome::Error(format!("unbound: {}", chord.label()))
            }
        }
    }

    pub(crate) fn press_global_main(&mut self, text: &str) -> Outcome {
        if text.eq_ignore_ascii_case("alt-f10") || text.eq_ignore_ascii_case("alt+f10") {
            return self.toggle_directory_tree(self.active);
        }
        // `Esc` на пустом фильтре останавливает идущую задачу: стоп только кнопкой
        // и протоколом означал, что с клавиатуры большую операцию не остановить.
        if (text.eq_ignore_ascii_case("escape") || text.eq_ignore_ascii_case("esc"))
            && self.pane(self.active).filter().is_empty()
            && let Some(job) = self.current_job()
        {
            return self.cancel_job(job.id);
        }
        let Some(chord) = Chord::parse(text) else {
            self.stats.errors += 1;
            return Outcome::Error(format!("unknown-key: {text}"));
        };
        match self.map.command_for(&chord) {
            Some(command) => self.dispatch_main(command),
            None => {
                self.stats.errors += 1;
                Outcome::Error(format!("unbound: {}", chord.label()))
            }
        }
    }

    pub fn dispatch_main(&mut self, command: Command) -> Outcome {
        let _ = self.drain_jobs();
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let outcome = self.with_dialog_owner(DialogOwner::Main, |this| {
            this.dispatch_panels_command(command)
        });
        self.ensure_visible_all();
        outcome
    }

    /// Любая команда проходит здесь: после неё окно прокрутки обеих панелей
    /// приведено в порядок. Иначе `state` показывал бы окно, из которого курсор
    /// уже уехал, и агент читал бы два разных ответа про одну панель.
    pub fn dispatch(&mut self, command: Command) -> Outcome {
        // Очередь двигается до команды: ответ на `status` обязан видеть уже
        // законченную работу, а не ту, что была закончена до неё.
        let _ = self.drain_jobs();
        // Протокольная команда также не должна обходить открытый модальный вопрос.
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let outcome = self.dispatch_command(command);
        self.ensure_visible_all();
        outcome
    }
}
