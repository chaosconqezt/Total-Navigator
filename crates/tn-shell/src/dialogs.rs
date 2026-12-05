//! Диалоги: поля, выбор, `dialog_choose`. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

/// Resolve a path-field value against the panel directory, then normalize `.`/`..`
/// without following symlinks or consulting the filesystem.
fn normalize_panel_path(base: &Path, entered: &Path) -> PathBuf {
    let joined = if entered.is_absolute() {
        entered.to_path_buf()
    } else {
        base.join(entered)
    };
    let rooted = joined.has_root();
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !normalized.pop() && !rooted {
                    normalized.push("..");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

impl Shell {
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    pub fn dialog_open(&mut self, dialog: Dialog) -> Outcome {
        if !matches!(dialog.kind, DialogKind::Name(NameAction::Rename)) {
            self.rename_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Split) {
            self.split_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Attributes) {
            self.attributes_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Properties) {
            self.properties_targets.clear();
            self.properties_snapshots.clear();
        }
        let title = dialog.title.clone();
        self.dialog_owner = self.dialog_owner_hint;
        self.dialog = Some(dialog);
        Outcome::Question(title)
    }

    /// Полный снимок текста/каретки из настоящего GPUI Input. Не синтезирует набор
    /// посимвольно: мышиное выделение и вставка сохраняют свои точные байтовые смещения.
    pub fn dialog_input_changed(
        &mut self,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog.as_mut()
            && dialog.has_input()
        {
            dialog.set_input_state(text, caret, selection);
            if dialog.is_filter() {
                filter = Some(dialog.text.clone());
            }
        }
        if let Some(text) = filter {
            self.pane_mut(self.active).set_filter(text);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Снимок отдельного поля формы из GPUI Input.
    pub fn dialog_field_changed(
        &mut self,
        index: usize,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.set_field_state(index, text, caret, selection);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Снимок даты из GPUI Input. Здесь временно допускается неполная дата —
    /// окончательная проверка остаётся у действия «Применить».
    pub fn dialog_date_changed(&mut self, id: &str, text: &str) -> Outcome {
        let Some(dialog) = self.dialog.as_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        match dialog.set_date(id, text) {
            Ok(()) => Outcome::Done,
            Err(code) => Outcome::Error(code.to_string()),
        }
    }

    pub fn dialog_type(&mut self, text: &str) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog.as_mut()
            && dialog.has_input()
        {
            dialog.insert(text);
            if dialog.is_filter() {
                filter = Some(dialog.text.clone());
            }
        }
        // Форма массового переименования: превью пересчитывается на каждый
        // символ, иначе «заменить» пришлось бы проверять вслепую.
        self.refresh_mass_rename();
        if let Some(text) = filter {
            // Список меняется под пальцами: фильтр применяется на каждый символ,
            // а не после `Enter` — иначе быстрый фильтр не быстрый.
            self.pane_mut(self.active).set_filter(text);
        }
        Outcome::Done
    }

    /// Стрелка в поле диалога: каретка на букву влево или вправо.
    pub fn dialog_move_caret(&mut self, left: bool) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.move_caret(left);
        }
        Outcome::Done
    }

    /// Выделить всё поле диалога: следующим набором текст заменяется целиком.
    pub fn dialog_select_all(&mut self) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.select_all();
        }
        Outcome::Done
    }

    pub fn dialog_backspace(&mut self) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.backspace();
            if dialog.is_filter() {
                filter = Some(dialog.text.clone());
            }
        }
        if let Some(text) = filter {
            self.pane_mut(self.active).set_filter(text);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// `Tab` в форме: перейти к следующему полю и пересчитать превью.
    pub fn dialog_step_field(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.step_field(delta);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Перейти к полю по номеру (мышь, протокол). Номер — с нуля, как в форме.
    pub fn dialog_focus_field(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.focus_field(index);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Поставить курсор списка выбора на строку (клик мышью в окне).
    pub fn dialog_pick_to(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.pick_to(index);
        }
        Outcome::Done
    }

    /// Цифра в списке выбора: строка `1`…`9` и сразу `Enter`, как в истории TC.
    /// Номер за пределом списка ничего не делает — окно остаётся открытым.
    pub fn dialog_pick_number(&mut self, text: &str) -> Outcome {
        let Some(digit) = digit_of(text) else {
            return Outcome::Done;
        };
        let index = digit.saturating_sub(1);
        let moved = self
            .dialog
            .as_mut()
            .map(|dialog| dialog.pick_to(index))
            .unwrap_or(false);
        if moved {
            return self.dialog_accept();
        }
        Outcome::Done
    }

    /// Стрелка в списке выбора (`DialogKind::Pick`).
    pub fn dialog_pick_step(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.pick_step(delta);
        }
        Outcome::Done
    }

    /// Курсор строк свойств: стрелки ходят по таблице, а не по кнопкам.
    pub(crate) fn dialog_row_step(&mut self, delta: isize) -> Outcome {
        match self.dialog.as_mut() {
            Some(dialog) => {
                dialog.step_row(delta);
                Outcome::Done
            }
            None => Outcome::Error("dialog-closed".to_string()),
        }
    }

    /// Поставить курсор таблицы свойств на строку (клик по полю даты в окне).
    pub fn dialog_focus_row(&mut self, index: usize) -> Outcome {
        let Some(dialog) = self.dialog.as_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if dialog.focus_row(index) {
            Outcome::Done
        } else {
            Outcome::Error("no-row".to_string())
        }
    }

    /// Переключить конкретную галочку свойств по номеру строки (клик по `Checkbox`).
    pub fn dialog_toggle_row_at(&mut self, index: usize) -> Outcome {
        let Some(dialog) = self.dialog.as_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if matches!(dialog.kind, DialogKind::Transfer { .. }) {
            dialog.cycle_transfer_policy();
            return Outcome::Done;
        }
        if dialog.toggle_row_at(index) {
            Outcome::Done
        } else {
            Outcome::Error("no-row".to_string())
        }
    }

    /// Переключить галочку под курсором. `Space` в свойствах — это она; на строке
    /// сведения не меняется ничего, и это не ошибка.
    pub fn dialog_toggle_row(&mut self) -> Outcome {
        let Some(dialog) = self.dialog.as_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if matches!(dialog.kind, DialogKind::Transfer { .. }) {
            dialog.cycle_transfer_policy();
            return Outcome::Done;
        }
        if dialog.toggle_row() {
            return Outcome::Done;
        }
        // Дата не переключается, зато `Space` на ней ставит текущее время — это
        // и есть взятая из TC «кнопка Текущие»: тронул строку и применил.
        let Some(id) = dialog
            .rows()
            .get(dialog.row_cursor())
            .map(|row| row.id.clone())
        else {
            return Outcome::Error("no-row".to_string());
        };
        let now = format_time(std::time::SystemTime::now());
        match dialog.set_date(&id, &now) {
            Ok(()) => Outcome::Done,
            Err(code) => Outcome::Error(code.to_string()),
        }
    }

    /// `dialog date <id> <значение|now>`: вписать дату в строку окна свойств. Значение проверяется
    /// сразу, а не при «Применить»: опечатка в дате должна быть слышна там, где её сделали.
    pub fn dialog_set_date(&mut self, id: &str, text: &str) -> Outcome {
        if self.dialog.is_none() {
            return Outcome::Error("dialog-closed".to_string());
        }
        let value = if text.trim() == "now" {
            format_time(std::time::SystemTime::now())
        } else if parse_time(text).is_some() {
            text.trim().to_string()
        } else {
            return Outcome::Error(format!("bad-date: {id}"));
        };
        let Some(dialog) = self.dialog.as_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        match dialog.set_date(id, &value) {
            Ok(()) => Outcome::Done,
            Err(code) => Outcome::Error(code.to_string()),
        }
    }

    pub fn dialog_move_choice(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.move_choice(delta);
        }
        Outcome::Done
    }

    /// Чем кончается вопрос «сохранить изменения?»: закрыть окно правки или
    /// открыть файл, который ждал ответа (`EditorIntent::Open`), или закрыть окно
    /// (`EditorIntent::Close`). Намерение помнится до конца цепочки вопросов (аудит 03.12).
    pub(crate) fn finish_editor_question(&mut self) -> Outcome {
        match self.editor_intent.take() {
            Some(EditorIntent::Open(path)) => self.open_edit_path_sync_now(&path),
            Some(EditorIntent::OpenBackground(path)) => self.open_edit_path_now(&path),
            Some(EditorIntent::Close) | None => self.close_editor_now(),
        }
    }

    /// Продолжить то, ради чего сохранение и начиналось: закрыть окно или открыть отложенный файл.
    /// Зовётся после ответа на второй вопрос; без намерения ничего не делает — так `F2` из середины
    /// правки не закрывает окно (аудит 03.12).
    pub(crate) fn resume_editor_intent(&mut self) -> Outcome {
        if self.editor_intent.is_none() {
            return Outcome::Done;
        }
        self.finish_editor_question()
    }

    /// `Escape`: закрыть диалог. Ожидающая операция при этом не выполняется. У быстрого фильтра `Esc` —
    /// «снять фильтр»: фильтр, который нельзя убрать той же клавишей, что и поставил, бесполезен (`KEYS.md` §6).
    pub fn dialog_cancel(&mut self) -> Outcome {
        // Отказ закрывает вопрос — и отложенный тоже показываем: он ждал не ответа, а места.
        let outcome = self.dialog_cancel_now();
        if self.dialog.is_none() {
            self.dialog_owner = DialogOwner::Main;
            if let Some(next) = self.resume_held_results() {
                return next;
            }
        }
        outcome
    }

    fn dialog_cancel_now(&mut self) -> Outcome {
        let was_filter = self.dialog.as_ref().is_some_and(Dialog::is_filter);
        self.dialog = None;
        self.pending_op = None;
        // **Список, закрытый без выбора, не оставляет намерения** (`FM-95`).
        //
        // `pending_pick` раньше переживал отмену: для `GoTo` это было безобидно (следующий
        // список всё равно его перезапишет), а для `TrashRestore` — нет. Человек открыл
        // корзину, нажал `Esc`, потом открыл поиск и выбрал попадание — и приложение
        // вернуло бы из корзины файл, которого он не выбирал. Одно место чистит все списки,
        // потому что это правило про `pending_pick`, а не про конкретный экран.
        self.pending_pick = None;
        // Вопрос о правке закрыт без ответа — намерение тоже.
        self.editor_intent = None;
        // И вопросы об удалении: снимки относятся к ответу, которого не будет.
        self.pending_delete = None;
        self.pending_transfer = None;
        self.query_edit = None;
        self.rename_target = None;
        self.split_target = None;
        self.attributes_target = None;
        self.properties_targets.clear();
        self.properties_snapshots.clear();
        self.recovery_pending_parts.clear();
        self.recovery_pending_dismiss = None;
        // Форма массового переименования закрыта — её снимок тоже.
        self.mass_rename = None;
        if was_filter {
            self.pane_mut(self.active).set_filter(String::new());
        }
        Outcome::Done
    }

    pub fn dialog_accept(&mut self) -> Outcome {
        let Some(dialog) = self.dialog.as_ref() else {
            return Outcome::Error("dialog-empty".to_string());
        };
        let Some(choice) = dialog.selected_choice() else {
            return Outcome::Error("dialog-empty".to_string());
        };
        let disabled = (choice == Choice::Apply && !dialog.dirty())
            || (dialog.has_input() && choice.is_default() && dialog.text.trim().is_empty());
        if disabled {
            return Outcome::Done;
        }
        self.dialog_choose(choice)
    }

    /// Выбор кнопки: одна и та же дверь для мыши, `Enter`, стрелок и протокола.
    pub fn dialog_choose(&mut self, choice: Choice) -> Outcome {
        let outcome = self.dialog_choose_now(choice);
        // Ответ закрыл вопрос — показываем следующий отложенный, если он ждал своей очереди
        // (`FM-89`, №2): иначе второй вопрос так и остался бы без ответа, а его задача — без
        // продолжения.
        if self.dialog.is_none() {
            self.dialog_owner = DialogOwner::Main;
            if let Some(next) = self.resume_held_results() {
                return next;
            }
        }
        outcome
    }

    fn dialog_choose_now(&mut self, choice: Choice) -> Outcome {
        let Some(dialog) = self.dialog.clone() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if !dialog.choices.contains(&choice) {
            return Outcome::Error(format!("bad-choice: {}", choice.id()));
        }
        self.dialog = None;
        if matches!(choice, Choice::Cancel | Choice::No) {
            self.rename_target = None;
            self.split_target = None;
            self.attributes_target = None;
            if matches!(dialog.kind, DialogKind::Properties) {
                self.properties_targets.clear();
                self.properties_snapshots.clear();
            }
            self.pending_op = None;
            self.editor_intent = None;
            self.query_edit = None;
            // **«Отмена» — такой же отказ, как `Esc`** (`FM-97`): список, закрытый кнопкой,
            // не оставляет намерения. Иначе выбор в следующем списке выполнил бы действие
            // закрытого — для `TrashRestore` это возврат файла, которого не выбирали.
            self.pending_pick = None;
            // «Нет» — такой же отказ, как `Esc`: подтверждение относится к ответу, которого не будет,
            // и оставленный снимок однажды удалил бы старый выбор (`FM-85`, уточнено аудитом).
            self.pending_delete = None;
            self.pending_transfer = None;
            self.recovery_pending_parts.clear();
            self.recovery_pending_dismiss = None;
            // Форма массового переименования отменена: её снимок больше не нужен.
            self.mass_rename = None;
            if dialog.is_filter() {
                self.pane_mut(self.active).set_filter(String::new());
            }
            return Outcome::Done;
        }
        let reusable = matches!(
            dialog.kind,
            DialogKind::Name(_)
                | DialogKind::Mask(_)
                | DialogKind::ReplaceText
                // Свойства: не записалось — окно открывается снова с теми же
                // галочками, а не с потерянной правкой.
                | DialogKind::Properties
                // «Сохранить как…»: путь не подошёл (пустой, существует) — поле остаётся.
                | DialogKind::SaveViewAs
                | DialogKind::SaveEditorAs
        );
        let outcome = match dialog.kind {
            DialogKind::Name(NameAction::CreateDir) => self.create_dir_here(&dialog.text),
            DialogKind::Name(NameAction::CreateFile) => self.create_file_here(&dialog.text),
            DialogKind::Name(NameAction::Rename) => self.rename_from_dialog(&dialog.text),
            // Имя сохранённого запроса (`FM-65`): файлов не касается, только вход поиска.
            DialogKind::Name(NameAction::QuerySave) => self.apply_query_save_now(&dialog.text),
            DialogKind::Name(NameAction::QueryRename) => match self.query_edit {
                Some(crate::QueryEdit::Rename(index)) => {
                    let outcome = self.apply_query_rename(index, &dialog.text);
                    if matches!(outcome, Outcome::Done) {
                        self.query_edit = None;
                    }
                    outcome
                }
                _ => Outcome::Error("no-query-edit".to_string()),
            },
            // «Сохранить как…» у правки: если это сохраняло безымянный файл при закрытии
            // или открытии другого, после успешной записи продолжаем отложенное намерение.
            DialogKind::SaveEditorAs => {
                let saved = self.editor_save_as(Path::new(dialog.text.trim()));
                if matches!(saved, Outcome::Done) {
                    self.resume_editor_intent()
                } else {
                    saved
                }
            }
            DialogKind::OpenEditorPath => {
                self.open_edit_path_from_dialog(Path::new(dialog.text.trim()))
            }
            DialogKind::Transfer { moving } => {
                let target = dialog.text.trim();
                if target.is_empty() {
                    Outcome::Error("bad-path: empty".to_string())
                } else {
                    let sources = self
                        .pending_transfer
                        .take()
                        .unwrap_or_else(|| self.selection(self.active));
                    let policy = match dialog.transfer_policy_index() {
                        1 => ConflictPolicy::Skip,
                        2 => ConflictPolicy::Overwrite,
                        3 => ConflictPolicy::KeepBoth,
                        _ => ConflictPolicy::Ask,
                    };
                    self.transfer(
                        if moving { "move" } else { "copy" },
                        &sources,
                        Path::new(target),
                        policy,
                        moving,
                    )
                }
            }
            DialogKind::Mask(MaskAction::Mark) => self.mark_mask(&dialog.text),
            DialogKind::Mask(MaskAction::Unmark) => self.unmark_mask(&dialog.text),
            DialogKind::Confirm(action) => match action {
                ConfirmAction::TrashDelete | ConfirmAction::PermanentDelete => {
                    let mode = match action {
                        ConfirmAction::TrashDelete => DeleteMode::Trash,
                        _ => DeleteMode::Permanent,
                    };
                    // Снимок из вопроса, а не новый: вопрос и действие относятся к одному
                    // элементу, иначе имя подменили бы между ними (`FM-85`).
                    match self.pending_delete.take() {
                        Some(targets) => self.delete_exact(targets, mode),
                        // Дверь, поднявшая вопрос без снимков (протокол, старый путь):
                        // поведение прежнее — снимок снимается в момент действия.
                        None => self.delete_selection(mode),
                    }
                }
                // Уборка временных файлов прерванной операции (`FM-62`): список был в вопросе,
                // удаление — окончательное и только по «да».
                // Дубль имени запроса (`FM-65`, вилка C): «да» заменяет запись, «нет» оставляет как было.
                ConfirmAction::QueryReplace => match choice {
                    Choice::Yes => match self.pending_query_save.take() {
                        Some(saved) => self.store_query_now(saved),
                        None => Outcome::Done,
                    },
                    _ => {
                        self.pending_query_save = None;
                        Outcome::Done
                    }
                },
                ConfirmAction::RecoveryClean => match choice {
                    Choice::Yes => self.recovery_clean_now(),
                    _ => Outcome::Done,
                },
                ConfirmAction::RecoveryDismiss => match choice {
                    Choice::Yes => self.recovery_dismiss_now(),
                    _ => Outcome::Done,
                },
                // Смешанные концы строк: «Привести к LF» меняет буфер, затем запись;
                // «Оставить как было» пишет файл как есть; «Отмена» не пишет ничего.
                ConfirmAction::EditorMixedEol => match choice {
                    Choice::ConvertLf => {
                        let saved = self.editor_save_as_lf();
                        if let Outcome::Error(code) = saved {
                            return Outcome::Error(code);
                        }
                        if let Some(question) = self.dialog() {
                            return Outcome::Question(question.title.clone());
                        }
                        self.resume_editor_intent()
                    }
                    Choice::KeepAsIs => {
                        let saved = self.editor_save_as_was();
                        if let Outcome::Error(code) = saved {
                            return Outcome::Error(code);
                        }
                        if let Some(question) = self.dialog() {
                            return Outcome::Question(question.title.clone());
                        }
                        self.resume_editor_intent()
                    }
                    _ => Outcome::Done,
                },
                // «Сохранить изменения?» при закрытии правки. «Не сохранять» —
                // сознательный отказ от правки, «Отмена» оставляет окно как было.
                ConfirmAction::EditorSave => match choice {
                    Choice::Save => {
                        let saved = self.editor_save();
                        if let Outcome::Error(code) = saved {
                            return Outcome::Error(code);
                        }
                        // Запись могла не случиться и без ошибки: файл правили
                        // снаружи — тогда открыт вопрос «Заменить?», и это он, а
                        // не «не сохранено».
                        if let Some(question) = self.dialog() {
                            return Outcome::Question(question.title.clone());
                        }
                        if self.editor().is_some_and(|editor| editor.is_dirty()) {
                            return Outcome::Error("unsaved".to_string());
                        }
                        self.finish_editor_question()
                    }
                    Choice::Discard => self.finish_editor_question(),
                    _ => {
                        self.editor_intent = None;
                        Outcome::Done
                    }
                },
                // «Заменить?» — запись поверх чужой правки: это и есть осознанное
                // `F2` после вопроса, тот же путь, что `editor overwrite`. Если сохранение
                // началось из закрытия или открытия другого файла, после записи возвращаемся
                // туда же: иначе окно оставалось, а отложенный файл не открывался (аудит 03.12).
                ConfirmAction::EditorOverwrite => match choice {
                    Choice::Overwrite => {
                        let written = self.editor_overwrite();
                        if let Outcome::Error(code) = written {
                            return Outcome::Error(code);
                        }
                        if self.dialog().is_some() {
                            return Outcome::Question(
                                self.dialog().map(|d| d.title.clone()).unwrap_or_default(),
                            );
                        }
                        self.resume_editor_intent()
                    }
                    _ => {
                        // Отказ от замены отменяет и отложенное закрытие/открытие.
                        self.editor_intent = None;
                        Outcome::Done
                    }
                },
                // «Перечитать» — это `F5` с силой: буфер заменяется тем, что на диске.
                ConfirmAction::EditorReload => match choice {
                    Choice::Reload => self.editor_reload_force(),
                    _ => Outcome::Done,
                },
                ConfirmAction::LowSpace => match choice {
                    Choice::Yes => self.continue_low_space(),
                    _ => {
                        self.pending_op = None;
                        Outcome::Done
                    }
                },
            },
            DialogKind::Conflict => self.resolve_conflict(choice),
            // У свойств нет действия: окно прочитано и закрывается.
            DialogKind::ColorReplace => {
                // Диалог к этому моменту уже снят (`self.dialog = None` выше),
                // поэтому старый цвет и новый HEX берутся из снимка `dialog`.
                let old_hex = dialog.context.clone().unwrap_or_default();
                return self.editor_replace_color(&old_hex, &dialog.text);
            }
            DialogKind::Split => {
                // Диалог уже снят — снимок `dialog` держит введённый размер.
                self.split_from_dialog(&dialog.text)
            }
            DialogKind::Attributes => self.attributes_from_dialog(&dialog.text),
            // Поиск: три поля формы. Поля читаются до начала обхода — форма
            // закрывается сразу, дальше идёт задача в очереди.
            DialogKind::Search => match choice {
                Choice::Ok => {
                    let fields = dialog.fields();
                    let mask = fields.first().cloned().unwrap_or_default();
                    let content = fields.get(1).cloned().unwrap_or_default();
                    let yes = |index: usize| {
                        !matches!(
                            fields.get(index).map(|value| value.trim().to_lowercase()),
                            Some(value)
                                if value == "нет" || value == "no" || value == "n" || value == "0"
                        )
                    };
                    let subdirs = yes(2);
                    // Четвёртое поле — режим шаблона (`FM-95`): форма не только показывает
                    // режим из состояния, но и меняет его. Поле молча не спорит с дверью:
                    // `search_start_with` записывает выбор в `search.regex`, и `state` его видит.
                    let regex = yes(3);
                    self.search_start_with(&mask, &content, subdirs, regex)
                }
                _ => Outcome::Done,
            },
            DialogKind::Pick => self.apply_pick(&dialog),
            DialogKind::Path => {
                let text = dialog.text.trim();
                if text.is_empty() {
                    Outcome::Error("bad-path: empty".to_string())
                } else {
                    let current = self.pane(self.active).location().to_path_buf();
                    let path = normalize_panel_path(&current, Path::new(text));
                    self.navigate(self.active, &path)
                }
            }
            DialogKind::Properties => self.apply_properties(&dialog),
            DialogKind::EditorSaveWarning => self.resume_editor_intent(),
            DialogKind::Report => Outcome::Done,
            // Массовое переименование: план уже посчитан, остаётся выполнить пары.
            // Поля приходят аргументом — диалог к этому моменту уже закрыт.
            DialogKind::MassRename => match choice {
                Choice::Ok => self.apply_mass_rename(&dialog.fields()),
                _ => Outcome::Done,
            },
            // Поиск по открытому тексту: одно поле. Куда искать — решает то,
            // что открыто: правка важнее, просмотр следом.
            DialogKind::FindText => {
                if self.editor.is_some() {
                    self.editor_search(&dialog.text)
                } else if self.viewer.is_some() {
                    self.viewer_search(&dialog.text)
                } else {
                    Outcome::Error("no-text".to_string())
                }
            }
            // Переход к строке: поле проверяет `editor_goto_line`, он же и
            // отвечает номером выхода за предел («1..=N»), а не молчанием.
            DialogKind::GotoLine => {
                if self.editor.is_some() {
                    match dialog.text.trim().parse::<usize>() {
                        Ok(line) => self.editor_goto_line(line),
                        Err(_) => Outcome::Error("bad-line: not-a-number".to_string()),
                    }
                } else {
                    // В просмотре то же поле принимает и смещение (`0x1A40`).
                    self.viewer_goto(&dialog.text)
                }
            }
            // «Сохранить как…»: показанный текст или байты файла — под новым именем.
            DialogKind::SaveViewAs => self.viewer_save_as(Path::new(dialog.text.trim())),
            // Оглавление: `Enter` ведёт к выбранному заголовку. Номер строки
            // взят из разбора, а не из строки списка — подпись человеку можно
            // менять, номер строки в файле остаётся верным.
            DialogKind::Outline => {
                let index = dialog.pick_index();
                self.viewer_goto_heading_index(index)
            }
            DialogKind::ReplaceText => match choice {
                Choice::OverwriteAll => {
                    let fields = dialog.fields();
                    let find = fields.first().cloned().unwrap_or_default();
                    let replace = fields.get(1).cloned().unwrap_or_default();
                    // Режим виден по подписям полей: окно выражения называет первое поле
                    // «Выражение» (`FM-67`). Спрашивать второй раз «это выражение?» — лишний
                    // шаг; угадывать по виду строки — нельзя: `\d+` бывает и подстрокой.
                    if dialog.field_labels() == tn_core::dialog::REPLACE_REGEX_FIELD_LABELS {
                        self.editor_replace_regex(&find, &replace, false)
                    } else {
                        self.editor_replace(&find, &replace)
                    }
                }
                _ => Outcome::Done,
            },
            // Фильтр применён на набор: «Ок» только закрывает поле.
            DialogKind::Filter => Outcome::Done,
        };
        // Ошибка ввода не должна съедать введённое: диалог открывается снова с тем же текстом.
        if reusable && matches!(outcome, Outcome::Error(_)) {
            self.dialog = Some(dialog);
        }
        outcome
    }
}

#[cfg(all(test, unix))]
mod path_field_tests {
    use super::normalize_panel_path;
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn relative_panel_path_is_resolved_lexically_against_panel_location() {
        assert_eq!(
            normalize_panel_path(Path::new("/work/pane"), Path::new("sub/../next")),
            Path::new("/work/pane/next")
        );
        assert_eq!(
            normalize_panel_path(Path::new("/work/pane"), Path::new("../../outside")),
            Path::new("/outside")
        );
    }
}
