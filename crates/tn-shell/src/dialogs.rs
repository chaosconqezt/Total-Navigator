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

/// Вынуть намерение из слота, оставив `None`: ветки выбора забирают своё значение.
fn take_pending(pending: &mut PendingAction) -> PendingAction {
    std::mem::replace(pending, PendingAction::None)
}

impl Shell {
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialogs.last().map(|slot| &slot.dialog)
    }

    pub(crate) fn dialog_mut(&mut self) -> Option<&mut Dialog> {
        self.dialogs.last_mut().map(|slot| &mut slot.dialog)
    }

    /// Фокус сейчас в диалоге: инструмент получает клавиши только тогда.
    pub fn dialog_focused(&self) -> bool {
        self.dialogs.last().is_some_and(|slot| slot.focused)
    }

    /// Окно сообщает фактический фокус перед каждой клавишей: расфокусированный
    /// инструмент уступает клавиши панели, но остаётся открытым.
    pub fn set_dialog_focused(&mut self, focused: bool) {
        if let Some(slot) = self.dialogs.last_mut() {
            // Инструмент в своём окне сообщает фокус по id (`dialog_focus_slot`):
            // окно под ним не имеет права поставить ему `true`.
            if slot.dialog.is_tool_window() {
                if !focused {
                    slot.focused = false;
                }
            } else {
                slot.focused = focused;
            }
        }
    }

    /// Диалог забирает клавиши и команды: модальный — всегда, инструмент — только в фокусе.
    /// Единая проверка для всех гейтов `dialog-open`: наличие диалога само по себе
    /// больше ничего не блокирует.
    pub(crate) fn dialog_blocks(&self) -> bool {
        self.dialogs
            .last()
            .is_some_and(|slot| slot.dialog.is_modal() || slot.focused)
    }

    /// Операция ждёт ответа (конфликт или место): намерение уже в слоте диалога,
    /// но работа по-прежнему «не закончена» для статуса.
    pub(crate) fn pending_op_waiting(&self) -> bool {
        self.pending_op.is_some()
            || self
                .dialogs
                .iter()
                .any(|slot| matches!(slot.pending, PendingAction::Op(_)))
    }

    /// Число открытых слотов (дверь `dialog count`, `state.dialog.count`).
    pub fn dialog_count(&self) -> usize {
        self.dialogs.len()
    }

    /// Диалог по id слота: окно инструмента читает свой слот, а не верхний.
    pub fn dialog_by_id(&self, id: u64) -> Option<&Dialog> {
        self.dialogs
            .iter()
            .find(|slot| slot.id == id)
            .map(|slot| &slot.dialog)
    }

    /// Слоты с окнами ОС: `(id, заголовок)` — снимок для синхронизации окон в UI.
    pub fn tool_dialogs(&self) -> Vec<(u64, String)> {
        self.dialogs
            .iter()
            .filter(|slot| slot.dialog.is_tool_window())
            .map(|slot| (slot.id, slot.dialog.title.clone()))
            .collect()
    }

    /// Фокус слоту по id: слот становится верхним и сфокусированным, остальные
    /// теряют фокус. Модальный слот выше по стеку не даёт инструменту подняться
    /// над собой — вопрос сначала обязан получить ответ.
    pub fn dialog_focus_slot(&mut self, id: u64) -> Outcome {
        let Some(index) = self.dialogs.iter().position(|slot| slot.id == id) else {
            return Outcome::Error(format!("no-dialog: {id}"));
        };
        if self.dialogs[index + 1..]
            .iter()
            .any(|slot| slot.dialog.is_modal())
        {
            return Outcome::Error("dialog-modal-above".to_string());
        }
        let mut slot = self.dialogs.remove(index);
        for existing in &mut self.dialogs {
            existing.focused = false;
        }
        slot.focused = true;
        self.dialogs.push(slot);
        Outcome::Done
    }

    /// Снять фокус со слота по id.
    pub fn dialog_unfocus_slot(&mut self, id: u64) {
        if let Some(slot) = self.dialogs.iter_mut().find(|slot| slot.id == id) {
            slot.focused = false;
        }
    }

    /// Закрыть слот по id (крестик окна инструмента): тот же отказ, что `Esc`,
    /// но только для этого слота; остальные открытые не трогаются.
    pub fn dialog_cancel_slot(&mut self, id: u64) -> Outcome {
        let Some(index) = self.dialogs.iter().position(|slot| slot.id == id) else {
            return Outcome::Error("dialog-closed".to_string());
        };
        self.dialog_close_at(index);
        if let Some(next) = self.resume_held_results() {
            return next;
        }
        Outcome::Done
    }

    pub fn dialog_open(&mut self, dialog: Dialog) -> Outcome {
        if !matches!(dialog.kind, DialogKind::Name(NameAction::Rename)) {
            self.rename_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Split) {
            self.split_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Confirm(ConfirmAction::JoinFiles)) {
            self.join_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Confirm(ConfirmAction::TrashRestore)) {
            self.pending_trash_restore = None;
        }
        if !matches!(dialog.kind, DialogKind::Confirm(ConfirmAction::Paste)) {
            self.pending_paste = None;
        }
        if !matches!(dialog.kind, DialogKind::Confirm(ConfirmAction::Shortcut)) {
            self.shortcut_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Attributes) {
            self.attributes_target = None;
        }
        if !matches!(dialog.kind, DialogKind::Properties) {
            self.properties_targets.clear();
            self.properties_snapshots.clear();
        }
        if !matches!(dialog.kind, DialogKind::CompareTransfer) {
            self.pending_compare = None;
        }
        let title = dialog.title.clone();
        let owner = self.dialog_owner_hint;
        // Слот забирает staging-намерение, которое открыватель положил в поля
        // оболочки ДО этого вызова. Чужие staging при этом не трогаются — как и
        // раньше, их чистит только закрытие без ответа.
        let pending = match dialog.kind {
            DialogKind::Pick => PendingAction::Pick(self.pending_pick.take()),
            DialogKind::Name(NameAction::QueryRename) => {
                PendingAction::QueryEdit(self.query_edit.take())
            }
            DialogKind::Name(NameAction::Rename) => {
                PendingAction::Rename(self.rename_target.take())
            }
            DialogKind::Transfer { .. } => PendingAction::Transfer(self.pending_transfer.take()),
            DialogKind::CompareTransfer => PendingAction::Compare(self.pending_compare.take()),
            DialogKind::Confirm(ConfirmAction::TrashDelete | ConfirmAction::PermanentDelete) => {
                PendingAction::Delete(self.pending_delete.take())
            }
            DialogKind::Confirm(ConfirmAction::QueryReplace) => {
                PendingAction::QuerySave(self.pending_query_save.take())
            }
            DialogKind::Confirm(ConfirmAction::LowSpace) => {
                PendingAction::Op(self.pending_op.take())
            }
            DialogKind::Confirm(
                ConfirmAction::EditorSave
                | ConfirmAction::EditorOverwrite
                | ConfirmAction::EditorMixedEol,
            ) => PendingAction::Editor(self.editor_intent.take()),
            DialogKind::Confirm(ConfirmAction::RecoveryClean) => {
                PendingAction::RecoveryParts(std::mem::take(&mut self.recovery_pending_parts))
            }
            DialogKind::Confirm(ConfirmAction::RecoveryDismiss) => {
                PendingAction::RecoveryDismiss(self.recovery_pending_dismiss.take())
            }
            DialogKind::Conflict => PendingAction::Op(self.pending_op.take()),
            DialogKind::Split => PendingAction::Split(self.split_target.take()),
            DialogKind::Confirm(ConfirmAction::JoinFiles) => {
                PendingAction::Join(self.join_target.take())
            }
            DialogKind::Confirm(ConfirmAction::TrashRestore) => {
                PendingAction::TrashRestore(self.pending_trash_restore.take())
            }
            DialogKind::Confirm(ConfirmAction::Paste) => {
                PendingAction::Paste(self.pending_paste.take())
            }
            DialogKind::Confirm(ConfirmAction::Shortcut) => {
                PendingAction::Shortcut(self.shortcut_target.take())
            }
            DialogKind::Attributes => PendingAction::Attributes(self.attributes_target.take()),
            DialogKind::Properties => PendingAction::Properties {
                targets: std::mem::take(&mut self.properties_targets),
                snapshots: std::mem::take(&mut self.properties_snapshots),
            },
            DialogKind::MassRename => PendingAction::MassRename(self.mass_rename.take()),
            DialogKind::EditorSaveWarning | DialogKind::SaveEditorAs => {
                PendingAction::Editor(self.editor_intent.take())
            }
            _ => PendingAction::None,
        };
        self.next_dialog_id += 1;
        let slot = DialogSlot {
            id: self.next_dialog_id,
            owner,
            dialog,
            pending,
            // Только что открытый диалог в фокусе: окно переведёт фокус в поле следом,
            // а до того клавиши обязаны идти ему, а не панели под ним.
            focused: true,
        };
        // Открытие поверх открытого — новый верхний слот (шаг 3 FM-095): прежний
        // диалог не затирается, а остаётся под новым; модальный вопрос поверх
        // инструмента не даёт ему клавиш, пока не отвечен.
        for existing in &mut self.dialogs {
            existing.focused = false;
        }
        self.dialogs.push(slot);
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
        if let Some(dialog) = self.dialog_mut()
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
        if let Some(dialog) = self.dialog_mut() {
            dialog.set_field_state(index, text, caret, selection);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Снимок даты из GPUI Input. Здесь временно допускается неполная дата —
    /// окончательная проверка остаётся у действия «Применить».
    pub fn dialog_date_changed(&mut self, id: &str, text: &str) -> Outcome {
        let Some(dialog) = self.dialog_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        match dialog.set_date(id, text) {
            Ok(()) => Outcome::Done,
            Err(code) => Outcome::Error(code.to_string()),
        }
    }

    pub fn dialog_type(&mut self, text: &str) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog_mut()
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
        if let Some(dialog) = self.dialog_mut() {
            dialog.move_caret(left);
        }
        Outcome::Done
    }

    /// Выделить всё поле диалога: следующим набором текст заменяется целиком.
    pub fn dialog_select_all(&mut self) -> Outcome {
        if let Some(dialog) = self.dialog_mut() {
            dialog.select_all();
        }
        Outcome::Done
    }

    pub fn dialog_backspace(&mut self) -> Outcome {
        let mut filter = None;
        if let Some(dialog) = self.dialog_mut() {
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
        if let Some(dialog) = self.dialog_mut() {
            dialog.step_field(delta);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Перейти к полю по номеру (мышь, протокол). Номер — с нуля, как в форме.
    pub fn dialog_focus_field(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog_mut() {
            dialog.focus_field(index);
        }
        self.refresh_mass_rename();
        Outcome::Done
    }

    /// Поставить курсор списка выбора на строку (клик мышью в окне).
    pub fn dialog_pick_to(&mut self, index: usize) -> Outcome {
        if let Some(dialog) = self.dialog_mut() {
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
            .dialog_mut()
            .map(|dialog| dialog.pick_to(index))
            .unwrap_or(false);
        if moved {
            return self.dialog_accept();
        }
        Outcome::Done
    }

    /// Стрелка в списке выбора (`DialogKind::Pick`).
    pub fn dialog_pick_step(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog_mut() {
            dialog.pick_step(delta);
        }
        Outcome::Done
    }

    /// Курсор строк свойств: стрелки ходят по таблице, а не по кнопкам.
    pub(crate) fn dialog_row_step(&mut self, delta: isize) -> Outcome {
        match self.dialog_mut() {
            Some(dialog) => {
                dialog.step_row(delta);
                Outcome::Done
            }
            None => Outcome::Error("dialog-closed".to_string()),
        }
    }

    /// Поставить курсор таблицы свойств на строку (клик по полю даты в окне).
    pub fn dialog_focus_row(&mut self, index: usize) -> Outcome {
        let Some(dialog) = self.dialog_mut() else {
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
        let Some(dialog) = self.dialog_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if matches!(dialog.kind, DialogKind::CompareTransfer) {
            dialog.toggle_compare_row_at(index);
            return Outcome::Done;
        }
        if matches!(dialog.kind, DialogKind::Transfer { .. }) {
            // Строка 0 — политика конфликтов, строка 1 — проверка копии только этой передачи,
            // строка 2 — режим сравнения (FM-107, только у копирования).
            match index {
                1 => dialog.cycle_transfer_verify(),
                2 if matches!(dialog.kind, DialogKind::Transfer { moving: false }) => {
                    dialog.cycle_transfer_compare_mode()
                }
                _ => dialog.cycle_transfer_policy(),
            }
            return Outcome::Done;
        }
        if matches!(dialog.kind, DialogKind::Split) {
            dialog.cycle_split_delete_source();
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
        let Some(dialog) = self.dialog_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if matches!(dialog.kind, DialogKind::CompareTransfer) {
            dialog.toggle_compare_row();
            return Outcome::Done;
        }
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
        if self.dialog().is_none() {
            return Outcome::Error("dialog-closed".to_string());
        }
        let value = if text.trim() == "now" {
            format_time(std::time::SystemTime::now())
        } else if parse_time(text).is_some() {
            text.trim().to_string()
        } else {
            return Outcome::Error(format!("bad-date: {id}"));
        };
        let Some(dialog) = self.dialog_mut() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        match dialog.set_date(id, &value) {
            Ok(()) => Outcome::Done,
            Err(code) => Outcome::Error(code.to_string()),
        }
    }

    pub fn dialog_move_choice(&mut self, delta: isize) -> Outcome {
        if let Some(dialog) = self.dialog_mut() {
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
        if let Some(next) = self.resume_held_results() {
            return next;
        }
        outcome
    }

    fn dialog_cancel_now(&mut self) -> Outcome {
        match self.dialogs.len().checked_sub(1) {
            Some(last) => self.dialog_close_at(last),
            None => self.clear_dialog_staging(),
        }
        Outcome::Done
    }

    /// Вынуть слот по позиции с побочными эффектами отказа (`Esc`).
    fn dialog_close_at(&mut self, index: usize) {
        let was_filter = self.dialogs[index].dialog.is_filter();
        // FM-107: `Esc` в списке сравнения — назад в диалог передачи, а не выход:
        // источники и строки диалога лежат в намерении слота.
        let compare_back = if matches!(
            self.dialogs[index].dialog.kind,
            DialogKind::CompareTransfer
        ) {
            match &self.dialogs[index].pending {
                PendingAction::Compare(Some(pc)) => Some(pc.clone()),
                _ => None,
            }
        } else {
            None
        };
        // Слот вынут вместе с намерением; staging-поля ниже чистят только сирот,
        // поставленных без открытия (прежнее правило одного места — без изменений).
        self.dialogs.remove(index);
        self.clear_dialog_staging();
        if was_filter {
            self.pane_mut(self.active).set_filter(String::new());
        }
        if let Some(pc) = compare_back {
            self.reopen_transfer_dialog(&pc);
        }
    }

    /// Вернуться из сравнения в диалог передачи с теми же источниками,
    /// назначением и строками политики, проверки и режима сравнения (FM-107).
    pub(crate) fn reopen_transfer_dialog(&mut self, pc: &PendingCompare) -> Outcome {
        let names: Vec<String> = pc
            .sources
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        // Источники кладутся в staging и сразу уезжают в намерение нового слота
        // (`dialog_open` забирает их): второго хранения не заводим — иначе закрытый
        // без ответа диалог оставил бы старый список для следующего.
        self.pending_transfer = Some(pc.sources.clone());
        let outcome = self.dialog_open(Dialog::transfer(
            false,
            &names,
            &pc.destination.to_string_lossy(),
        ));
        if let Some(dialog) = self.dialog_mut() {
            dialog.set_transfer_policy(pc.policy_index);
            dialog.set_transfer_verify(pc.verify_index);
            dialog.set_transfer_compare_content(pc.content);
        }
        outcome
    }

    /// Открыть список сравнения по готовому отчёту (FM-107): строки в порядке
    /// отчёта, новые и изменённые отмечены, остальные — серым текстом без отметки.
    pub(crate) fn open_compare_dialog(&mut self, pc: PendingCompare) -> Outcome {
        let Some(report) = &pc.report else {
            return Outcome::Error("no-compare-report".to_string());
        };
        let lines: Vec<CompareLine> = report
            .rows
            .iter()
            .map(|row| CompareLine {
                id: row.rel.to_string_lossy().into_owned(),
                text: row.line(),
                checked: row.selectable(),
                selectable: row.selectable(),
            })
            .collect();
        let mut prompt = format!(
            "новых: {}, изменённых: {}, не проверено: {}, только в назначении: {}",
            report.count(tn_fs::treecompare::CompareStatus::New),
            report.count(tn_fs::treecompare::CompareStatus::Changed),
            report.count(tn_fs::treecompare::CompareStatus::Failed),
            report.count(tn_fs::treecompare::CompareStatus::DestOnly),
        );
        for note in &report.notes {
            prompt.push('\n');
            prompt.push_str(note);
        }
        self.pending_compare = Some(pc);
        self.dialog_open(Dialog::compare_copy(lines, &prompt))
    }

    /// Копировать отмеченные строки сравнения (FM-107): пары и проверка копии —
    /// из диалога передачи, где сравнение запускалось.
    fn copy_compare_checked(&mut self, dialog: &Dialog, pc: &PendingCompare) -> Outcome {
        let Some(report) = &pc.report else {
            return Outcome::Error("no-compare-report".to_string());
        };
        // Строки диалога идут в порядке строк отчёта: отмеченные переводятся
        // обратно в относительные пути отчёта, пары собирает движок.
        let checked: Vec<PathBuf> = dialog
            .compare_lines()
            .iter()
            .enumerate()
            .filter(|(_, line)| line.selectable && line.checked)
            .filter_map(|(index, _)| report.rows.get(index))
            .map(|row| row.rel.clone())
            .collect();
        let pairs = report.pairs(&checked);
        if pairs.is_empty() {
            return Outcome::Done;
        }
        let verify = match pc.verify_index {
            1 => tn_fs::ops::VerifyMode::Size,
            2 => tn_fs::ops::VerifyMode::SizeCrc32,
            3 => tn_fs::ops::VerifyMode::SizeSha256,
            _ => tn_fs::ops::VerifyMode::Off,
        };
        let sources: Vec<PathBuf> = pairs.iter().map(|pair| pair.source.clone()).collect();
        let entry = self.journal_intent("copy", &sources, Some(&pc.destination), false);
        let id = self.jobs.enqueue_copy_pairs(pairs, pc.destination.clone(), verify);
        self.link_journal(id, entry);
        Outcome::Queued(id)
    }

    /// Staging-поля закрытого диалога чистятся одним местом.
    fn clear_dialog_staging(&mut self) {
        self.pending_op = None;
        // **Список, закрытый без выбора, не оставляет намерения**.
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
        self.pending_compare = None;
        self.pending_paste = None;
        self.join_target = None;
        self.shortcut_target = None;
        self.pending_trash_restore = None;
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
    }

    pub fn dialog_accept(&mut self) -> Outcome {
        let Some(dialog) = self.dialog() else {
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
        // Иначе второй вопрос так и остался бы без ответа, а его задача — без
        // продолжения.
        if let Some(next) = self.resume_held_results() {
            return next;
        }
        outcome
    }

    fn dialog_choose_now(&mut self, choice: Choice) -> Outcome {
        let Some(slot) = self.dialogs.last() else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if !slot.dialog.choices.contains(&choice) {
            return Outcome::Error(format!("bad-choice: {}", choice.id()));
        }
        let Some(DialogSlot {
            id,
            owner,
            dialog,
            mut pending,
            focused,
        }) = self.dialogs.pop()
        else {
            return Outcome::Error("dialog-closed".to_string());
        };
        if matches!(choice, Choice::Cancel | Choice::No) {
            // FM-107: «Отмена» в списке сравнения — назад в диалог передачи.
            let compare_back = if matches!(dialog.kind, DialogKind::CompareTransfer) {
                match &pending {
                    PendingAction::Compare(Some(pc)) => Some(pc.clone()),
                    _ => None,
                }
            } else {
                None
            };
            self.rename_target = None;
            self.split_target = None;
            self.join_target = None;
            self.shortcut_target = None;
            self.pending_trash_restore = None;
            self.attributes_target = None;
            if matches!(dialog.kind, DialogKind::Properties) {
                self.properties_targets.clear();
                self.properties_snapshots.clear();
            }
            self.pending_op = None;
            self.editor_intent = None;
            self.query_edit = None;
            // **«Отмена» — такой же отказ, как `Esc`**: список, закрытый кнопкой,
            // не оставляет намерения. Иначе выбор в следующем списке выполнил бы действие
            // закрытого — для `TrashRestore` это возврат файла, которого не выбирали.
            self.pending_pick = None;
            // «Нет» — такой же отказ, как `Esc`: подтверждение относится к ответу, которого не будет,
            // И оставленный снимок однажды удалил бы старый выбор.
            self.pending_delete = None;
            self.pending_transfer = None;
            self.pending_paste = None;
            self.recovery_pending_parts.clear();
            self.recovery_pending_dismiss = None;
            // Форма массового переименования отменена: её снимок больше не нужен.
            self.mass_rename = None;
            if dialog.is_filter() {
                self.pane_mut(self.active).set_filter(String::new());
            }
            if let Some(pc) = compare_back {
                return self.reopen_transfer_dialog(&pc);
            }
            return Outcome::Done;
        }
        // Намерение правки возвращается в staging до действий: сохранение может
        // открыть следующий вопрос цепочки, и `dialog_open` заберёт его туда.
        if matches!(pending, PendingAction::Editor(_)) {
            if let PendingAction::Editor(intent) =
                std::mem::replace(&mut pending, PendingAction::None)
            {
                self.editor_intent = intent;
            }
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
                // Передача: пустой путь или отказ снимка не должны съедать диалог —
                // назначение и политика остаются на экране, как у Name-форм.
                | DialogKind::Transfer { .. }
        );
        let outcome = match dialog.kind {
            DialogKind::Name(NameAction::CreateDir) => self.create_dir_here(&dialog.text),
            DialogKind::Name(NameAction::CreateFile) => self.create_file_here(&dialog.text),
            DialogKind::Name(NameAction::Rename) => {
                let shot = match &pending {
                    PendingAction::Rename(shot) => shot.clone(),
                    _ => None,
                };
                self.rename_from_dialog(&dialog.text, shot)
            }
            // Имя сохранённого запроса: файлов не касается, только вход поиска.
            DialogKind::Name(NameAction::QuerySave) => self.apply_query_save_now(&dialog.text),
            DialogKind::Name(NameAction::QueryRename) => match &pending {
                PendingAction::QueryEdit(Some(crate::QueryEdit::Rename(index))) => {
                    self.apply_query_rename(*index, &dialog.text)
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
                } else if choice == Choice::Compare && !moving {
                    // FM-107: вместо копирования — фоновая задача сравнения.
                    // Диалог передачи уже закрыт выбором; всё нужное для возврата
                    // в него (`Esc` из списка или отмена задачи) лежит в намерении.
                    let sources = match take_pending(&mut pending) {
                        PendingAction::Transfer(sources) => {
                            sources.unwrap_or_else(|| self.selection(self.active))
                        }
                        _ => self.selection(self.active),
                    };
                    let destination = PathBuf::from(target);
                    let content = dialog.transfer_compare_content();
                    let job_id = self.jobs.enqueue_compare_transfer(
                        sources.clone(),
                        destination.clone(),
                        content,
                    );
                    self.pending_compare = Some(PendingCompare {
                        job_id,
                        sources,
                        destination,
                        policy_index: dialog.transfer_policy_index(),
                        verify_index: dialog.transfer_verify_index(),
                        content,
                        report: None,
                    });
                    Outcome::Done
                } else {
                    let sources = match take_pending(&mut pending) {
                        PendingAction::Transfer(sources) => {
                            sources.unwrap_or_else(|| self.selection(self.active))
                        }
                        _ => self.selection(self.active),
                    };
                    let policy = match dialog.transfer_policy_index() {
                        1 => ConflictPolicy::Skip,
                        2 => ConflictPolicy::Overwrite,
                        3 => ConflictPolicy::KeepBoth,
                        _ => ConflictPolicy::Ask,
                    };
                    let verify = match dialog.transfer_verify_index() {
                        1 => tn_fs::ops::VerifyMode::Size,
                        2 => tn_fs::ops::VerifyMode::SizeCrc32,
                        3 => tn_fs::ops::VerifyMode::SizeSha256,
                        _ => tn_fs::ops::VerifyMode::Off,
                    };
                    self.transfer_with_verify(
                        if moving { "move" } else { "copy" },
                        &sources,
                        Path::new(target),
                        policy,
                        moving,
                        verify,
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
                    // элементу, иначе имя подменили бы между ними.
                    match take_pending(&mut pending) {
                        PendingAction::Delete(Some(targets)) => self.delete_exact(targets, mode),
                        // Дверь, поднявшая вопрос без снимков (протокол, старый путь):
                        // поведение прежнее — снимок снимается в момент действия.
                        _ => self.delete_selection(mode),
                    }
                }
                // Уборка временных файлов прерванной операции: список был в вопросе,
                // удаление — окончательное и только по «да».
                // Дубль имени запроса «да» заменяет запись, «нет» оставляет как было.
                ConfirmAction::QueryReplace => match choice {
                    Choice::Yes => match take_pending(&mut pending) {
                        PendingAction::QuerySave(Some(saved)) => self.store_query_now(saved),
                        _ => Outcome::Done,
                    },
                    _ => Outcome::Done,
                },
                ConfirmAction::RecoveryClean => match choice {
                    Choice::Yes => {
                        let parts = match take_pending(&mut pending) {
                            PendingAction::RecoveryParts(parts) => parts,
                            _ => Vec::new(),
                        };
                        self.recovery_clean_now(parts)
                    }
                    _ => Outcome::Done,
                },
                ConfirmAction::RecoveryDismiss => match choice {
                    Choice::Yes => {
                        let dismiss = match take_pending(&mut pending) {
                            PendingAction::RecoveryDismiss(dismiss) => dismiss,
                            _ => None,
                        };
                        self.recovery_dismiss_now(dismiss)
                    }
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
                // Сборка из частей: вопрос назвал собранный файл; «да» ставит ту же
                // задачу, что и прежде, только теперь — после явного согласия.
                ConfirmAction::JoinFiles => match choice {
                    Choice::Yes => {
                        let shot = match take_pending(&mut pending) {
                            PendingAction::Join(shot) => shot,
                            _ => None,
                        };
                        match shot {
                            Some(shot) => self.enqueue_join(shot),
                            None => Outcome::Error("join-selection-unavailable".to_string()),
                        }
                    }
                    _ => Outcome::Done,
                },
                // Возврат из корзины: вопрос назвал исходный путь; «да» — та же очередь.
                ConfirmAction::TrashRestore => match choice {
                    Choice::Yes => {
                        let targets = match take_pending(&mut pending) {
                            PendingAction::TrashRestore(targets) => targets,
                            _ => None,
                        };
                        match targets {
                            Some(targets) => self.queue_trash_restore_selected(&targets, true),
                            None => Outcome::Done,
                        }
                    }
                    _ => Outcome::Done,
                },
                // Вставка из буфера: вопрос назвал источники и каталог (`context`);
                // снимки — те, что сняты при копировании/вырезании в буфер.
                ConfirmAction::Paste => match choice {
                    Choice::Yes => {
                        let pending = match take_pending(&mut pending) {
                            PendingAction::Paste(pending) => pending,
                            _ => None,
                        };
                        match pending {
                            Some((confirmed, cut)) => self.run_transfer_confirmed(
                                if cut { "cut-paste" } else { "copy-paste" },
                                cut,
                                confirmed,
                                PathBuf::from(dialog.context.clone().unwrap_or_default()),
                                ConflictPolicy::Ask,
                                false,
                                None,
                                self.verify,
                            ),
                            None => Outcome::Done,
                        }
                    }
                    _ => Outcome::Done,
                },
                // Ярлык: вопрос назвал будущий ярлык и цель; снимок сверяется заново.
                ConfirmAction::Shortcut => match choice {
                    Choice::Yes => {
                        let shot = match take_pending(&mut pending) {
                            PendingAction::Shortcut(shot) => shot,
                            _ => None,
                        };
                        match shot {
                            Some(shot) => self.create_shortcut_from_dialog(
                                &shot,
                                Path::new(dialog.context.as_deref().unwrap_or_default()),
                            ),
                            None => Outcome::Done,
                        }
                    }
                    _ => Outcome::Done,
                },
                ConfirmAction::LowSpace => match choice {
                    Choice::Yes => {
                        let op = match take_pending(&mut pending) {
                            PendingAction::Op(op) => op,
                            _ => None,
                        };
                        self.continue_low_space(op)
                    }
                    _ => Outcome::Done,
                },
            },
            DialogKind::Conflict => {
                let op = match take_pending(&mut pending) {
                    PendingAction::Op(op) => op,
                    _ => None,
                };
                self.resolve_conflict(choice, op)
            }
            // У свойств нет действия: окно прочитано и закрывается.
            DialogKind::ColorReplace => {
                // Слот к этому моменту уже вынут, поэтому старый цвет
                // и новый HEX берутся из снимка `dialog`.
                let old_hex = dialog.context.clone().unwrap_or_default();
                return self.editor_replace_color(&old_hex, &dialog.text);
            }
            DialogKind::Split => {
                // Слот уже вынут — снимок `dialog` держит введённый размер.
                let shot = match take_pending(&mut pending) {
                    PendingAction::Split(shot) => shot,
                    _ => None,
                };
                self.split_from_dialog(&dialog.text, shot, dialog.split_delete_source())
            }
            DialogKind::Attributes => {
                let shot = match take_pending(&mut pending) {
                    PendingAction::Attributes(shot) => shot,
                    _ => None,
                };
                self.attributes_from_dialog(&dialog.text, shot)
            }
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
                    // Четвёртое поле — режим шаблона: форма не только показывает
                    // режим из состояния, но и меняет его. Поле молча не спорит с дверью:
                    // `search_start_with` записывает выбор в `search.regex`, и `state` его видит.
                    let regex = yes(3);
                    self.search_start_with(&mask, &content, subdirs, regex)
                }
                _ => Outcome::Done,
            },
            DialogKind::Pick => {
                let action = match take_pending(&mut pending) {
                    PendingAction::Pick(action) => action,
                    _ => None,
                };
                self.apply_pick(&dialog, action)
            }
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
            DialogKind::Properties => match &mut pending {
                PendingAction::Properties { targets, snapshots } => {
                    self.apply_properties(&dialog, targets, snapshots)
                }
                _ => self.apply_properties(&dialog, &[], &mut Vec::new()),
            },
            DialogKind::EditorSaveWarning => self.resume_editor_intent(),
            DialogKind::Report => Outcome::Done,
            // Массовое переименование: план уже посчитан, остаётся выполнить пары.
            // Поля приходят аргументом — диалог к этому моменту уже закрыт.
            DialogKind::MassRename => match choice {
                Choice::Ok => {
                    let input = match take_pending(&mut pending) {
                        PendingAction::MassRename(input) => input,
                        _ => None,
                    };
                    self.apply_mass_rename(&dialog.fields(), input)
                }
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
                    // «Выражение». Спрашивать второй раз «это выражение?» — лишний
                    // шаг; угадывать по виду строки — нельзя: `\d+` бывает и подстрокой.
                    if dialog.field_labels() == tn_core::dialog::REPLACE_REGEX_FIELD_LABELS {
                        self.editor_replace_regex(&find, &replace, false)
                    } else {
                        self.editor_replace(&find, &replace)
                    }
                }
                _ => Outcome::Done,
            },
            // Список сравнения (FM-107): «Копировать выбранное» ставит пары в очередь.
            DialogKind::CompareTransfer => {
                let pc = match take_pending(&mut pending) {
                    PendingAction::Compare(pc) => pc,
                    _ => None,
                };
                match pc {
                    Some(pc) => self.copy_compare_checked(&dialog, &pc),
                    None => Outcome::Error("no-compare".to_string()),
                }
            }
            // Фильтр применён на набор: «Ок» только закрывает поле.
            DialogKind::Filter => Outcome::Done,
        };
        // Ошибка ввода не должна съедать введённое: диалог открывается снова с тем же текстом.
        // Слот возвращается целиком — с намерением, которое ветка не успела забрать
        // (у свойств снимки уже очищены внутри `apply_properties`, как было со staging).
        if reusable && matches!(outcome, Outcome::Error(_)) {
            self.dialogs.push(DialogSlot {
                id,
                owner,
                dialog,
                pending,
                focused,
            });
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
