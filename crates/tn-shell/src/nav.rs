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
        if self.pane(side).tree_mode() {
            if dy != 0 {
                self.pane_mut(side).directory_tree_mut().move_selection(dy);
            }
        } else if dy != 0 {
            self.pane_mut(side).move_cursor(dy);
        }
        Outcome::Done
    }

    pub(crate) fn cursor_page(&mut self, side: Side, direction: isize) -> Outcome {
        let page = self.window_rows as isize * direction;
        if self.pane(side).tree_mode() {
            self.pane_mut(side)
                .directory_tree_mut()
                .move_selection(page);
        } else {
            self.pane_mut(side).move_cursor(page);
        }
        Outcome::Done
    }

    /// Включить/выключить дерево только в заданной панели.
    pub fn toggle_directory_tree(&mut self, side: Side) -> Outcome {
        let enabled = self.pane_mut(side).toggle_tree_mode();
        if enabled {
            self.request_tree_pending(side);
        }
        Outcome::Done
    }

    /// Выбрать видимый узел дерева (дверь для мыши и протокола).
    pub fn tree_select(&mut self, side: Side, path: &Path) -> Outcome {
        if self.active != side {
            self.dispatch_switch(side);
        }
        if self.pane_mut(side).directory_tree_mut().select(path) {
            Outcome::Done
        } else {
            Outcome::Error("tree-row-not-visible".to_string())
        }
    }

    /// Переключить конкретную ветвь дерева и запросить её детей, если нужно.
    pub fn tree_toggle_node(&mut self, side: Side, path: &Path) -> Outcome {
        if self.active != side {
            self.dispatch_switch(side);
        }
        let toggled = self
            .pane_mut(side)
            .directory_tree_mut()
            .toggle_expanded(path);
        match toggled {
            Some(_) => {
                self.request_tree_pending(side);
                Outcome::Done
            }
            None => Outcome::Error("tree-node-not-found".to_string()),
        }
    }

    /// Двигать выделение по видимым узлам дерева.
    pub fn tree_move(&mut self, side: Side, delta: isize) -> Outcome {
        self.pane_mut(side)
            .directory_tree_mut()
            .move_selection(delta);
        Outcome::Done
    }

    /// Горизонтальная навигация по дереву: вправо раскрывает/заходит в ребёнка,
    /// влево сворачивает или выбирает родителя.
    pub fn tree_horizontal(&mut self, side: Side, right: bool) -> Outcome {
        let (selected, row) = {
            let tree = self.pane(side).directory_tree();
            let selected = tree.selected().to_path_buf();
            let row = tree
                .visible_rows()
                .into_iter()
                .find(|row| row.path == selected);
            (selected, row)
        };
        let Some(row) = row else { return Outcome::Done };
        if right {
            if row.expanded {
                if let Some(child) = self
                    .pane(side)
                    .directory_tree()
                    .visible_rows()
                    .into_iter()
                    .find(|candidate| {
                        candidate.depth == row.depth + 1
                            && candidate.path.parent() == Some(selected.as_path())
                    })
                {
                    self.pane_mut(side).directory_tree_mut().select(&child.path);
                }
            } else if self
                .pane_mut(side)
                .directory_tree_mut()
                .toggle_expanded(&selected)
                .is_some()
            {
                self.request_tree_pending(side);
            }
        } else if row.expanded {
            self.pane_mut(side)
                .directory_tree_mut()
                .toggle_expanded(&selected);
        } else if let Some(parent) = selected.parent() {
            self.pane_mut(side).directory_tree_mut().select(parent);
        }
        Outcome::Done
    }

    /// Перейти в выбранный каталог, не трогая вторую панель.
    pub fn tree_activate(&mut self, side: Side) -> Outcome {
        if self.active != side {
            self.dispatch_switch(side);
        }
        let selected = self.pane(side).directory_tree().selected().to_path_buf();
        if selected == self.pane(side).location() {
            return Outcome::Done;
        }
        self.navigate(side, &selected)
    }

    /// Сколько весит каталог, если это уже посчитано.
    pub fn measured_size(&self, path: &Path) -> Option<u64> {
        self.measured.get(path).copied()
    }

    /// Посчитан ли размер каталога целиком. `Some(false)` — счёт оборвали или часть
    /// дерева не читается: число есть, но оно занижено (`FM-64D`).
    pub fn measured_complete(&self, path: &Path) -> Option<bool> {
        self.measured
            .contains_key(path)
            .then(|| !self.measured_partial.contains(path))
    }

    /// Идёт ли сейчас счёт размера — для строки состояния.
    pub fn measuring(&self) -> Option<&Path> {
        self.measuring.as_deref()
    }

    /// Короткая сводка для строки состояния окна: что отмечено, что считается.
    /// Текст живёт здесь, а не во вьюхе, — иначе окно и протокол начнут считать
    /// по-своему (I16).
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
        if self.measuring.is_some() {
            parts.push("считаю размер".to_string());
        }
        // Ветка знает, что часть дерева закрыта, и говорит это здесь же: молча
        // выпавший каталог читался бы как «файлов нет», хотя они есть.
        // Список панели мог оборваться на середине: чтение упало после первой партии, и без
        // этой строки префикс каталога читался бы как весь каталог (`FM-55`, №10).
        if let Some(why) = &self.scan_failed[self.active.index()] {
            parts.push(format!("список неполон: {why}"));
        }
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

    /// Сбросить фильтр заданной панели, в том числе неактивной.
    pub fn clear_filter(&mut self, side: Side) -> Outcome {
        self.pane_mut(side).set_filter(String::new());
        Outcome::Done
    }

    /// Курсор по номеру строки с единицы, как в текстовом экране.
    pub fn set_cursor_row(&mut self, row: usize) -> Outcome {
        let side = self.active;
        if self.pane(side).tree_mode() {
            let rows = self.pane(side).directory_tree().visible_rows();
            let Some(target) = rows.get(row.saturating_sub(1)) else {
                return Outcome::Error("bad-row".to_string());
            };
            let path = target.path.clone();
            return self.tree_select(side, &path);
        }
        let last = self.pane(side).rows().len().saturating_sub(1);
        let index = row.saturating_sub(1).min(last);
        let visible = self.window_rows;
        let pane = self.pane_mut(side);
        pane.set_cursor(index);
        pane.ensure_visible(visible);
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
        if self.pane(side).tree_mode() {
            self.pane_mut(side)
                .directory_tree_mut()
                .move_selection(delta);
        } else {
            self.pane_mut(side).scroll_by(delta, rows);
        }
        Outcome::Done
    }

    /// Ползунок полосы панели: доля хода → верхняя строка окна. Считает та же
    /// `textwin::scroll_for_fraction`, что и полоса окон `F3`/`F4`: две полосы одного окна
    /// не могут двигать по-разному (I16). Курсор модель подтягивает в окно сама.
    pub fn panel_scroll_fraction(&mut self, side: Side, fraction: f64) -> Outcome {
        self.panel_scroll_fraction_with_rows(side, fraction, self.window_rows)
    }

    /// Ползунок с вместимостью именно текущей раскладки (в stacked-панели получают половину строк).
    pub fn panel_scroll_fraction_with_rows(
        &mut self,
        side: Side,
        fraction: f64,
        visible_rows: usize,
    ) -> Outcome {
        let visible = visible_rows.max(1);
        if self.pane(side).tree_mode() {
            let rows = self.pane(side).directory_tree().visible_rows();
            let Some(first) = tn_core::textwin::scroll_for_fraction(rows.len(), visible, fraction)
            else {
                return Outcome::Error("invalid-scroll-fraction".to_string());
            };
            // Метрика дерева строит окно вокруг выделенного узла; чтобы доля полосы
            // задавала именно верх окна, выбираем узел в середине целевой страницы.
            let selected = first
                .saturating_add(visible / 2)
                .min(rows.len().saturating_sub(1));
            if let Some(row) = rows.get(selected) {
                self.pane_mut(side).directory_tree_mut().select(&row.path);
            }
        } else {
            let total = self.pane(side).rows().len();
            let Some(top) = tn_core::textwin::scroll_for_fraction(total, visible, fraction) else {
                return Outcome::Error("invalid-scroll-fraction".to_string());
            };
            self.pane_mut(side).scroll_to(top, visible);
        }
        Outcome::Done
    }

    /// Сортировка по ключу с явным направлением (`sort size desc` в протоколе).
    /// Доля левой панели — одна дверь для мыши, двойного клика по границе и протокола
    /// (`panels split <доля>`). За пределами `PANEL_SPLIT_MIN..=MAX` — отказ, а не подрезка:
    /// подрезка молча даёт не то число, которое просили, и `state` расходится с жестом.
    pub fn set_panel_split(&mut self, fraction: f64) -> Outcome {
        if !(PANEL_SPLIT_MIN..=PANEL_SPLIT_MAX).contains(&fraction) {
            return Outcome::Error(format!(
                "split-out-of-range: {fraction:.2} ({PANEL_SPLIT_MIN}..={PANEL_SPLIT_MAX})"
            ));
        }
        self.layout.split = fraction;
        // Поровну — это и есть «одинаковые размеры»; сдвиг границы снимает флаг.
        self.layout.equal = (fraction - PANEL_SPLIT_EQUAL).abs() < f64::EPSILON.max(1e-6);
        Outcome::Done
    }

    /// Клик по заголовку колонки: повторный клик по той же колонке переворачивает порядок,
    /// клик по другой — ставит её по возрастанию (как в TC). Та же дверь, что `Ctrl+F3..F6`:
    /// `Pane::set_sort_key` держит правило в одном месте, окно только передаёт клик.
    pub fn sort_column(&mut self, side: Side, key: SortKey) -> Outcome {
        self.sort(side, key)
    }

    /// Клик по вкладке: номер с нуля, отказ — номера нет.
    pub fn tab_select(&mut self, side: Side, index: usize) -> Outcome {
        if self.tabs_mut(side).select_index(index) {
            self.scan_active_tab_if_needed(side);
            Outcome::Done
        } else {
            Outcome::Error(format!("no-tab: {index}"))
        }
    }

    /// Перетаскивание вкладки: `from` на место `to`, номера с нуля.
    pub fn tab_move(&mut self, side: Side, from: usize, to: usize) -> Outcome {
        if self.tabs_mut(side).move_tab(from, to) {
            Outcome::Done
        } else {
            Outcome::Error(format!("no-tab: {from} -> {to}"))
        }
    }

    /// Drop панели использует тот же диалог передачи и снимки выбора, что F5/F6.
    /// `destination` уже разрешён как каталог: если курсор цели стоял на файле,
    /// фронтенд передаёт корень второй панели. Диалог остаётся обязательным.
    pub fn panel_drop_transfer(
        &mut self,
        source: Side,
        row: usize,
        destination: &Path,
        copy: bool,
    ) -> Outcome {
        if self.dialog.is_some() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(source).rows().get(row) else {
            return Outcome::Error("no-drop-source".to_string());
        };
        if entry.kind() == tn_core::entry::EntryKind::Parent {
            return Outcome::Error("no-drop-source".to_string());
        }
        self.dispatch_switch(source);
        self.pane_mut(source).set_cursor(row);
        let outcome = self.ask_transfer(!copy);
        if self.dialog.is_some() {
            let path = destination.to_string_lossy().into_owned();
            let _ = self.dialog_type(&path);
        }
        outcome
    }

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

    /// Имена-кандидаты `.tn-part-*` в панели; принадлежность операции и содержимое не доказаны
    /// (`FS-SAFETY.md` §1.5).
    pub fn leftover_parts(&self, side: Side) -> Vec<PathBuf> {
        ops::leftover_parts(self.pane(side).location())
    }

    /// Показать кандидатов на уборку в обеих панелях; префикс не доказывает их происхождение.
    /// Окончательное удаление начинается только после отдельного подтверждения списка.
    pub fn clean_parts(&mut self) -> Outcome {
        if self.dialog.is_some() {
            return Outcome::Error("dialog-already-open".to_string());
        }
        let mut parts: Vec<PathBuf> = [Side::Left, Side::Right]
            .into_iter()
            .flat_map(|side| self.leftover_parts(side))
            .collect();
        parts.sort();
        parts.dedup();
        self.ask_clean_parts(parts, "parts-none")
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
