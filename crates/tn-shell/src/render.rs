//! Текстовый экран и снимок панели..

use super::*;

impl Shell {
    pub(crate) fn sort(&mut self, side: Side, key: SortKey) -> Outcome {
        self.pane_mut(side).set_sort_key(key);
        self.remember_view(side);
        Outcome::Done
    }

    /// Текстовый экран (`docs/HEADLESS.md` §4).
    pub fn render(&self) -> String {
        self.render_opts(false)
    }

    /// `screen --sizes`: те же строки плюс колонки размера и даты изменения.
    pub fn render_opts(&self, sizes: bool) -> String {
        self.render_inner(sizes, true)
    }

    /// Тело экрана; статусная строка — только когда попросили явно: рама
    /// ставит свой футер и не должна платить за статус дважды за кадр.
    fn render_inner(&self, sizes: bool, status_line: bool) -> String {
        let mut out = String::new();
        // «Скрыть неактивную панель»: на экране остаётся одна — активная.
        let sides: Vec<Side> = if self.layout.hide_inactive {
            vec![self.active]
        } else {
            vec![Side::Left, Side::Right]
        };
        for &side in &sides {
            out.push_str(&self.header(side));
            out.push('\n');
        }
        for side in sides {
            out.push_str(&format!("---- {} ----\n", side.id()));
            out.push_str(&self.render_pane(side, sizes));
        }
        // «Панели одна над другой» — это раскладка окна; в тексте она видна
        // подписью, чтобы протокол не выдавал её за обычный вид.
        if self.layout.stacked {
            out.push_str("-- панели одна над другой --\n");
        }
        // Строка подсказки — между панелями и итогом: отметки, что отменит `Ctrl+Z`, «считаю размер»
        // и **непрочитанные каталоги ветки**. Раньше она была только в окне, и в протоколе неполное
        // дерево выглядело полным.
        let hint = self.hint_line();
        if !hint.is_empty() {
            out.push_str(&hint);
            out.push('\n');
        }
        out.push_str("----\n");
        if status_line {
            out.push_str(&self.status());
            out.push('\n');
        }
        out
    }

    /// Рама окна: то же окно, но в рамке ровно `width` колонок.
    /// `screen` отдаёт панели, `dialog` — содержимое, и ни то ни другое не говорит, **где** стоят
    /// строки; «кнопки уехали или нет» проверяется только геометрией. Поэтому рама печатает шапку,
    /// тело и футер внутри границ, а полосу кнопок ставит последней строкой тела (`HEADLESS.md`).
    pub fn render_frame(&self, width: usize) -> String {
        let width = width.max(FRAME_MIN_WIDTH);
        // Внутри рамки: `│ ` … ` │` — столбец на границу и отступ с двух сторон.
        let inner = width.saturating_sub(4);
        let mut body: Vec<String> = Vec::new();
        if let Some(dialog) = self.dialog() {
            // Диалог не длиннее окна: список свойств бывает выше экрана, и раньше
            // полоса кнопок уезжала за нижнюю границу — обещание «кнопки последние»
            // держалось только на коротких вопросах.
            body.extend(clip_frame_body(
                frame_dialog(dialog, inner),
                self.window_rows,
                inner,
            ));
        } else {
            // Диалога нет — в теле то же, что на экране: панели и их шапки.
            // Строка состояния уходит в футер ниже, поэтому здесь её не просим:
            // считать статус дважды за кадр (а в дереве — строить список
            // видимых строк дважды) незачем.
            for line in self.render_inner(false, false).lines() {
                let line = line.trim_end();
                if line.is_empty() {
                    continue;
                }
                body.push(fit(line, inner));
            }
        }
        let mut out = String::new();
        out.push_str(&frame_edge('┌', '┐', width));
        out.push_str(&frame_text(&frame_header(self, inner), inner));
        out.push_str(&frame_edge('├', '┤', width));
        for line in body {
            out.push_str(&frame_text(&line, inner));
        }
        out.push_str(&frame_edge('├', '┤', width));
        out.push_str(&frame_text(&self.status(), inner));
        out.push_str(&frame_edge('└', '┘', width));
        out
    }

    pub(crate) fn header(&self, side: Side) -> String {
        let pane = self.pane(side);
        let role = if side == self.active {
            "ACTIVE"
        } else {
            "      "
        };
        let arrow = if pane.sort().ascending { '↑' } else { '↓' };
        let filter = format!(
            "\"{}\"",
            if pane.filter().is_empty() {
                "-"
            } else {
                pane.filter()
            }
        );
        let suffix = if side == self.active {
            ""
        } else {
            "  (inactive)"
        };
        // Список поиска — не каталог: шапка называет это словом, без новых цветов.
        let virtual_mark = if self.search_panel[side.index()].is_some() {
            "  [список поиска]"
        } else if pane.tree_mode() {
            "  [дерево каталогов]"
        } else {
            ""
        };
        format!(
            "{role} {name}  {path}{virtual_mark}  sort={key}{arrow}  filter={filter}{suffix}",
            name = side.id(),
            path = pane.location().display(),
            key = pane.sort().key.id(),
        )
    }

    pub(crate) fn render_pane(&self, side: Side, sizes: bool) -> String {
        let pane = self.pane(side);
        if pane.tree_mode() {
            return self.render_tree_pane(side);
        }
        // «Краткий» — только имена: колонки размера и даты прячутся, даже если
        // протокол спросил `screen --sizes`. Флаг включает колонки только в
        // подробном режиме.
        let sizes = sizes && pane.view() == tn_core::pane::ViewMode::Detailed;
        let rows = pane.rows();
        let cursor = pane.cursor();
        let mut out = String::new();
        if rows.is_empty() {
            return out;
        }

        // Окно — из панели, а не «вокруг курсора»: иначе колесо было бы не видно.
        // Начальную строку считаем без мутации и без клона всей панели.
        let start = pane.visible_start(RENDER_WINDOW);
        let end = (start + RENDER_WINDOW).min(rows.len());

        if start > 0 {
            out.push_str("   ...\n");
        }
        for (index, entry) in rows.iter().enumerate().take(end).skip(start) {
            let cursor_mark = if index == cursor { '>' } else { ' ' };
            let mark = if pane.is_marked_row(index) { '*' } else { ' ' };
            let hidden = if entry.is_hidden() { 'h' } else { ' ' };
            let name = display_name(entry);
            if sizes {
                out.push_str(&format!(
                    "{cursor_mark}{number:>4}{mark}{hidden} {name:<32} {size:>10}  {time}\n",
                    number = index + 1,
                    size = if entry.is_dir() {
                        match self.measured.get(entry.path()) {
                            // Неполный счёт — с `≥`: то же правило, что у снапшота окна.
                            Some(bytes) if self.measured_partial.contains(entry.path()) => {
                                format!("≥{bytes}")
                            }
                            Some(bytes) => bytes.to_string(),
                            None => "<dir>".to_string(),
                        }
                    } else {
                        entry.size().to_string()
                    },
                    time = entry
                        .modified()
                        .map(format_time)
                        .unwrap_or_else(|| "-".to_string()),
                ));
            } else {
                out.push_str(&format!(
                    "{cursor_mark}{number:>4}{mark}{hidden} {name}\n",
                    number = index + 1,
                ));
            }
        }
        if end < rows.len() {
            out.push_str("   ...\n");
        }
        out
    }

    fn render_tree_pane(&self, side: Side) -> String {
        let tree = self.pane(side).directory_tree();
        // Окно вокруг выбранной строки — без материализации всего раскрытого
        // дерева: плоский список нужен только этому куску.
        let (Some(selected), total) = tree.selected_and_visible_count() else {
            return String::new();
        };
        let start = selected.saturating_sub(RENDER_WINDOW / 2);
        let end = (start + RENDER_WINDOW).min(total);
        let rows = tree.visible_rows_window(start, end - start);
        let mut out = String::new();
        if start > 0 {
            out.push_str("   ...\n");
        }
        for (offset, row) in rows.iter().enumerate() {
            let index = start + offset;
            let cursor = if row.selected { '>' } else { ' ' };
            let twisty = if !row.expandable {
                ' '
            } else if row.expanded {
                'v'
            } else {
                '>'
            };
            let current = if row.current { '*' } else { ' ' };
            let name = row
                .path
                .file_name()
                .unwrap_or(row.path.as_os_str())
                .to_string_lossy();
            out.push_str(&format!(
                "{cursor}{number:>4} {indent}{twisty}{current} {name}\n",
                number = index + 1,
                indent = "  ".repeat(row.depth),
            ));
        }
        if end < total {
            out.push_str("   ...\n");
        }
        out
    }

    pub(crate) fn status(&self) -> String {
        let pane = self.pane(self.active);
        let (position, total) = if pane.tree_mode() {
            let (selected, total) = pane.directory_tree().selected_and_visible_count();
            let position = selected.map_or(0, |index| index + 1);
            (position, total)
        } else {
            let position = if pane.rows().is_empty() {
                0
            } else {
                pane.cursor() + 1
            };
            (position, pane.rows().len())
        };
        let tabs = self.tabs(self.active);
        let mut status = format!(
            "status: {side} {position}/{total} · marks {marks} ({size}) · jobs {jobs} · tabs {tab}/{count}",
            side = self.active.id(),
            total = total,
            marks = pane.marked_count(),
            size = human_size(pane.marked_bytes()),
            jobs = self.open_jobs(),
            tab = tabs.active_index() + 1,
            count = tabs.count(),
        );
        // Свободное место тома активной панели — только когда поток уже ответил:
        // «не знаю» молчит, а не притворяется нулём.
        if let Some(bytes) = self.free_space(self.active) {
            status.push_str(&format!(" · free {}", free_text(bytes)));
        }
        // Счёт размера идёт в фоне; «считаю» — это то, что человек вправе знать,
        // иначе прочерк в колонке выглядит как «тут ничего нет».
        // Строка о списке поиска и о файле запросов: оба события человек узнаёт здесь, а не
        // догадывается по изменившемуся экрану.
        if let Some(note) = self.queries_note.as_ref().or(self.search.note.as_ref()) {
            status.push_str(&format!(" · {note}"));
        }
        if let Some(path) = &self.measuring {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            status.push_str(&format!(" · считаю размер: {name}"));
        }
        status
    }

    /// Незавершённые работы: очередь плюс перенос, ждущий ответа о конфликте. Оба — «работа не
    /// закончена», и статус обязан видеть и то, и другое.
    pub fn open_jobs(&self) -> usize {
        self.jobs.open() + usize::from(self.pending_op_waiting())
    }

    /// Есть ли запрошенные, но ещё не применённые чтения каталогов.
    pub fn has_pending_scans(&self) -> bool {
        !self.pending_scans.is_empty()
    }

    pub fn current_job(&self) -> Option<jobs::Current> {
        self.jobs.current()
    }

    /// Снимок панели для вьюхи: имена, размеры, даты и три флага строки. Вьюха не должна ходить в
    /// `Pane` и решать, что такое отметка или курсор: `tn-ui` только раскладывает готовые строки в роли.
    pub fn snapshot(&self, side: Side) -> PaneSnapshot {
        let pane = self.pane(side);
        let cursor = pane.cursor();
        PaneSnapshot {
            path: pane.location().display().to_string(),
            active: self.active == side,
            filter: pane.filter().to_string(),
            scroll: pane.scroll(),
            view: pane.view(),
            marked_only: pane.marked_only(),
            rows: pane
                .rows()
                .iter()
                .enumerate()
                .map(|(index, entry)| RowSnapshot {
                    name: display_name(entry),
                    path: entry.path().display().to_string(),
                    thumb: self
                        .thumb_of(entry.path(), Stamp::new(entry.size(), entry.modified()))
                        .map(|thumb| thumb.label()),
                    size: if entry.is_dir() {
                        match self.measured.get(entry.path()) {
                            // Неполный счёт помечен вопросом: число есть, но оно занижено,
                            // И «≥» честнее, чем молчаливая точность.
                            Some(bytes) if self.measured_partial.contains(entry.path()) => {
                                format!("≥{}", human_size(*bytes))
                            }
                            Some(bytes) => human_size(*bytes),
                            None => "<dir>".to_string(),
                        }
                    } else {
                        human_size(entry.size())
                    },
                    date: entry
                        .modified()
                        .map(format_time)
                        .unwrap_or_else(|| "-".to_string()),
                    kind: entry.kind(),
                    cursor: index == cursor,
                    marked: pane.is_marked_row(index),
                    hidden: entry.is_hidden(),
                })
                .collect(),
        }
    }
}
