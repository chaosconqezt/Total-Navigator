//! Панель: окно, курсор, отметки, клики, сортировка. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    /// Сколько строк модель считает видимыми — для строки состояния и тестов.
    pub fn window_rows(&self) -> usize {
        self.window_rows
    }

    /// Привести прокрутку обеих панелей в порядок.
    pub(crate) fn ensure_visible_all(&mut self) {
        let rows = self.window_rows;
        for side in [Side::Left, Side::Right] {
            self.pane_mut(side).ensure_visible(rows);
        }
    }

    /// Один шаг курсора в списке (`dx` в списке не двигает курсор — правило TC).
    pub(crate) fn cursor_step(&mut self, side: Side, _dx: isize, dy: isize) -> Outcome {
        if dy != 0 {
            self.pane_mut(side).move_cursor(dy);
        }
        Outcome::Done
    }

    pub(crate) fn cursor_page(&mut self, side: Side, direction: isize) -> Outcome {
        let page = self.window_rows as isize * direction;
        self.pane_mut(side).move_cursor(page);
        Outcome::Done
    }

    /// Сколько весит каталог, если это уже посчитано.
    pub fn measured_size(&self, path: &Path) -> Option<u64> {
        self.measured.get(path).copied()
    }

    /// Идёт ли сейчас счёт размера — для строки состояния.
    pub fn measuring(&self) -> Option<&Path> {
        self.measuring.as_deref()
    }

    /// Короткая сводка для строки состояния окна: что отмечено, что можно
    /// отменить, что считается. Текст живёт здесь, а не во вьюхе, — иначе окно и
    /// протокол начнут считать по-своему (I16).
    pub fn hint_line(&self) -> String {
        let pane = self.pane(self.active);
        let mut parts: Vec<String> = Vec::new();
        if pane.marked_count() > 0 {
            parts.push(format!(
                "отмечено {} ({})",
                pane.marked_count(),
                human_size(pane.marked_bytes())
            ));
        }
        if let Some((kind, items, complete)) = self.undo_next() {
            parts.push(format!(
                "отменить: {kind} ({items}{})",
                if complete {
                    ""
                } else {
                    ", не целиком"
                }
            ));
        }
        if self.measuring.is_some() {
            parts.push("считаю размер".to_string());
        }
        // Ветка знает, что часть дерева закрыта, и говорит это здесь же: молча
        // выпавший каталог читался бы как «файлов нет», хотя они есть.
        let failed = &self.branch_failed[self.active.index()];
        if let Some((where_, why)) = failed.first() {
            parts.push(format!(
                "не прочитано каталогов: {} ({}: {why})",
                failed.len(),
                where_.display()
            ));
        }
        parts.join(" · ")
    }

    pub fn mark_mask(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        let count = self.pane_mut(side).mark_mask(mask);
        if count == 0 {
            Outcome::Error("no-match".to_string())
        } else {
            Outcome::Done
        }
    }

    pub fn unmark_mask(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        // Снятие по маске, которая никого не нашла, — это не «сделано»: человек
        // иначе не поймёт, почему отметки на месте (в отличие от «уже снято»).
        let count = self.pane_mut(side).unmark_mask(mask);
        if count == 0 {
            Outcome::Error("no-match".to_string())
        } else {
            Outcome::Done
        }
    }

    /// Отметка строки по номеру с экрана (1-based) — для протокола.
    pub fn mark_row(&mut self, row: usize, marked: bool) -> Outcome {
        let side = self.active;
        let last = self.pane(side).rows().len().saturating_sub(1);
        let index = row.saturating_sub(1).min(last);
        let path = self
            .pane(side)
            .rows()
            .get(index)
            .map(|entry| entry.path().to_path_buf());
        match path {
            Some(path) => {
                self.pane_mut(side).set_marked(&path, marked);
                Outcome::Done
            }
            None => Outcome::Error("empty-pane".to_string()),
        }
    }

    /// Переключение активной панели по имени — для протокола (`panel right`).
    pub fn dispatch_switch(&mut self, side: Side) -> Outcome {
        self.active = side;
        Outcome::Done
    }

    pub fn set_hidden(&mut self, show: bool) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_show_hidden(show);
        Outcome::Done
    }

    pub fn set_filter(&mut self, text: &str) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_filter(text.to_string());
        Outcome::Done
    }

    /// Курсор по номеру строки с единицы, как в текстовом экране.
    pub fn set_cursor_row(&mut self, row: usize) -> Outcome {
        let side = self.active;
        let last = self.pane(side).rows().len().saturating_sub(1);
        let index = row.saturating_sub(1).min(last);
        self.pane_mut(side).set_cursor(index);
        Outcome::Done
    }

    /// Клик мышью по строке панели: сначала панель становится активной (иначе
    /// клик по «не той» панели двигал бы курсор в другой), потом курсор встаёт
    /// на строку. Номер строки — тот же, что видит человек: с единицы, как в `screen`.
    pub fn click_at(&mut self, side: Side, row: usize) -> Outcome {
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.set_cursor_row(row)
    }

    /// `Ctrl+клик` по строке панели: переключить отметку без сдвига курсора вниз.
    pub fn click_mark(&mut self, side: Side, row: usize) -> Outcome {
        if row == 0 {
            return Outcome::Error("bad-row".to_string());
        }
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.pane_mut(side).toggle_mark_at_row(row - 1);
        Outcome::Done
    }

    /// `Shift+клик` по строке панели: отметить диапазон от якоря/курсора до строки.
    pub fn click_range(&mut self, side: Side, row: usize) -> Outcome {
        if row == 0 {
            return Outcome::Error("bad-row".to_string());
        }
        if self.active != side {
            self.dispatch_switch(side);
        }
        self.pane_mut(side).extend_marks_to(row - 1);
        Outcome::Done
    }

    /// Клик по кнопке диалога: то же, что `answer <id>`, но с проверкой id.
    pub fn click_choice(&mut self, id: &str) -> Outcome {
        if self.dialog.is_none() {
            return Outcome::Error("no-dialog".to_string());
        }
        match Choice::from_id(id) {
            Some(choice) => {
                if self
                    .dialog
                    .as_ref()
                    .map(|dialog| dialog.choices.contains(&choice))
                    .unwrap_or(false)
                {
                    self.dialog_choose(choice)
                } else {
                    Outcome::Error(format!("no-such-choice: {id}"))
                }
            }
            None => Outcome::Error(format!("unknown-choice: {id}")),
        }
    }

    /// Колесо: прокрутить активную панель на `delta` строк (`wheel down 3`).
    /// Курсор подтягивается только если иначе уехал бы с экрана — правило TC.
    pub fn scroll(&mut self, delta: isize) -> Outcome {
        // Открытый просмотр — то, что видно: колесо листает его, а не список под ним.
        if self.viewer.is_some() {
            return self.viewer_scroll(delta);
        }
        // В редакторе колесо не двигает панель под ним: это был бы «скролл не туда».
        if self.editor.is_some() {
            return Outcome::Done;
        }
        let side = self.active;
        let rows = self.window_rows;
        self.pane_mut(side).scroll_by(delta, rows);
        Outcome::Done
    }

    /// Сортировка по ключу с явным направлением (`sort size desc` в протоколе).
    pub fn set_sort(&mut self, key: SortKey, ascending: bool) -> Outcome {
        let side = self.active;
        let mut spec = self.pane(side).sort();
        spec.key = key;
        spec.ascending = ascending && key.has_direction();
        self.pane_mut(side).set_sort(spec);
        self.remember_view(side);
        Outcome::Done
    }

    // ---- Остатки операций ----------------------------------------------

    /// Остатки прерванных операций (`.tn-part-*`) в панели — то, что не должно
    /// исчезать молча: файл наш, но данные в нём неполные (`FS-SAFETY.md` §1.5).
    pub fn leftover_parts(&self, side: Side) -> Vec<PathBuf> {
        ops::leftover_parts(self.pane(side).location())
    }

    /// Убрать остатки в обеих панелях. Только по явной команде человека:
    /// приложение само не решает, что чужой `.tn-part-*` ему больше не нужен.
    pub fn clean_parts(&mut self) -> Outcome {
        let mut removed = Vec::new();
        for side in [Side::Left, Side::Right] {
            for path in self.leftover_parts(side) {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed.push(path),
                    Err(error) => {
                        self.stats.errors += 1;
                        return Outcome::Error(format!("{}: {}", path.display(), error));
                    }
                }
            }
        }
        self.last_op = Some(LastOp {
            kind: "clean-parts",
            report: OpReport {
                files: removed.len(),
                ..OpReport::default()
            },
        });
        if removed.is_empty() {
            Outcome::Error("parts-none".to_string())
        } else {
            Outcome::Done
        }
    }

    // ---- Операции ------------------------------------------------------

    /// Что берём в операцию: отмеченное, а если отметок нет — строку под курсором.
    /// `..` не берётся никогда: это переход.
    pub fn selection(&self, side: Side) -> Vec<PathBuf> {
        let pane = self.pane(side);
        let marked = pane.marked();
        if !marked.is_empty() {
            return marked
                .iter()
                .map(|entry| entry.path().to_path_buf())
                .collect();
        }
        match pane.cursor_entry() {
            Some(entry) if entry.kind() != EntryKind::Parent => vec![entry.path().to_path_buf()],
            _ => Vec::new(),
        }
    }

    /// Каталог назначения — вторая панель (`FS-SAFETY.md` и TC: «в другую панель»).
    pub fn destination_dir(&self, side: Side) -> PathBuf {
        self.pane(side.other()).location().to_path_buf()
    }

    // ---- Меню и палитра ------------------------------------------------

    // ---- Настройка клавиш ----------------------------------------------
}
