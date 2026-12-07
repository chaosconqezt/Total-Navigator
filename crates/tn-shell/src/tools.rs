//! Контрольные суммы, части, атрибуты, свойства, файловые операции. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    pub fn open_cursor_dir_in(&mut self, target: Side) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = if entry.is_dir() {
            entry.path().to_path_buf()
        } else {
            match entry.path().parent() {
                Some(parent) => parent.to_path_buf(),
                None => return Outcome::Error("no-parent".to_string()),
            }
        };
        self.navigate(target, &path)
    }

    pub fn save_selection(&mut self) -> Outcome {
        let paths = self.pane(self.active).mark_paths();
        if paths.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        self.saved_selection = paths;
        Outcome::Done
    }

    /// «Восстановить выделение»: отметить сохранённое, что ещё на месте.
    pub fn restore_selection(&mut self) -> Outcome {
        if self.saved_selection.is_empty() {
            return Outcome::Error("nothing-saved".to_string());
        }
        let saved = self.saved_selection.clone();
        let count = self.pane_mut(self.active).restore_marks(&saved);
        if count == 0 {
            return Outcome::Error("nothing-restored".to_string());
        }
        Outcome::Done
    }

    /// Сколько путей сохранено — для `state` и проверок.
    pub fn saved_selection(&self) -> &[PathBuf] {
        &self.saved_selection
    }

    /// Последний отчёт о суммах.
    pub fn last_checksums(&self) -> Option<&jobs::DigestReport> {
        self.last_checksums.as_ref()
    }

    /// «Сравнить по содержимому…»: файл под курсором против файла другой панели. Сравнение — по
    /// байтам, без чтения целиком в память: два потока по 64 КиБ. Итог — «одинаковые» или первое
    /// расхождение с номером байта.
    pub fn compare_by_content(&mut self) -> Outcome {
        let left = self.pane(Side::Left).cursor_entry().cloned();
        let right = self.pane(Side::Right).cursor_entry().cloned();
        let (Some(left), Some(right)) = (left, right) else {
            return Outcome::Error("empty-pane".to_string());
        };
        if left.kind() != EntryKind::File {
            return Outcome::Error(format!("not-a-file: {}", left.path().display()));
        }
        if right.kind() != EntryKind::File {
            return Outcome::Error(format!("not-a-file: {}", right.path().display()));
        }
        // Оба файла читаются целиком — это работа потока задач: в потоке окна гигабайты
        // значили «Не отвечает» (аудит 011, A4). Отчёт откроется, когда задача придёт.
        let id = self.jobs.enqueue_report(
            "compare",
            vec![left.path().to_path_buf(), right.path().to_path_buf()],
            jobs::ReportWork::Compare {
                left: left.path().to_path_buf(),
                right: right.path().to_path_buf(),
            },
        );
        Outcome::Queued(id)
    }

    /// «Посчитать CRC-суммы…»: файлы под отметкой, а если её нет — под курсором.
    pub fn checksums_count(&mut self) -> Outcome {
        let side = self.active;
        let files = self.files_for_checksums(side);
        if files.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        Outcome::Queued(self.jobs.enqueue_digest(files))
    }

    /// Файлы, для которых считаются суммы: отмеченные файлы или файл под курсором.
    pub(crate) fn files_for_checksums(&self, side: Side) -> Vec<PathBuf> {
        let pane = self.pane(side);
        let marked: Vec<PathBuf> = pane
            .marked()
            .iter()
            .filter(|entry| entry.kind() == EntryKind::File)
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if !marked.is_empty() {
            return marked;
        }
        match pane.cursor_entry() {
            Some(entry) if entry.kind() == EntryKind::File => vec![entry.path().to_path_buf()],
            _ => Vec::new(),
        }
    }

    /// «Проверить CRC-суммы…»: файл-список `.sfv` под курсором.
    pub fn checksums_verify(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() != EntryKind::File {
            return Outcome::Error("not-a-file".to_string());
        }
        let extension = entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if extension != "sfv" {
            return Outcome::Error(format!("unsupported-checksum-list: {extension}"));
        }
        // Список хеширует каждый свой файл — минуты на больших списках, поэтому в очереди,
        // а не в потоке окна (аудит 011, A4). Отчёт откроется по завершении задачи.
        // Источники задачи — файлы из списка: по ним пред-замер считает итог прогресса,
        // а не по самому `.sfv`.
        let id = self.jobs.enqueue_report(
            "verify",
            verify_sources(entry.path()),
            jobs::ReportWork::Verify(entry.path().to_path_buf()),
        );
        Outcome::Queued(id)
    }

    /// «Разбить файл…»: спросить размер части.
    pub fn ask_split(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() != EntryKind::File {
            return Outcome::Error("not-a-file".to_string());
        }
        let shot = match ops::snapshot(entry.path()) {
            Ok(shot) if !shot.is_symlink && !shot.is_dir => shot,
            Ok(_) => return Outcome::Error("not-a-file".to_string()),
            Err(error) => return Outcome::Error(error.wire()),
        };
        self.split_target = Some(shot);
        self.dialog_open(Dialog::split(
            &entry.path().display().to_string(),
            &format!("{}", tn_fs::DEFAULT_PART_SIZE / (1024 * 1024)).replace("1", "1M"),
        ))
    }

    /// Прямая команда: выбор фиксируется при постановке в очередь.
    pub fn apply_split(&mut self, size: &str) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let shot = match ops::snapshot(entry.path()) {
            Ok(shot) if !shot.is_symlink && !shot.is_dir => shot,
            Ok(_) => return Outcome::Error("not-a-file".to_string()),
            Err(error) => return Outcome::Error(error.wire()),
        };
        self.enqueue_split(shot, size, false)
    }

    pub(crate) fn split_from_dialog(
        &mut self,
        size: &str,
        shot: Option<tn_fs::ops::Snapshot>,
        delete_source: bool,
    ) -> Outcome {
        let Some(shot) = shot else {
            return Outcome::Error("split-selection-unavailable".to_string());
        };
        self.enqueue_split(shot, size, delete_source)
    }

    fn enqueue_split(
        &mut self,
        shot: tn_fs::ops::Snapshot,
        size: &str,
        delete_source: bool,
    ) -> Outcome {
        let Some(part) = parse_size(size) else {
            return Outcome::Error("bad-size".to_string());
        };
        if !shot.still_same() {
            return Outcome::Error(tn_fs::FsError::ElementChanged { path: shot.path }.wire());
        }
        let path = shot.path.clone();
        let journal = self.journal_intent("split", std::slice::from_ref(&path), None, false);
        let id =
            self.jobs
                .enqueue_report("split", vec![path], jobs::ReportWork::Split {
                    shot,
                    part,
                    delete_source,
                });
        self.link_journal(id, journal);
        Outcome::Queued(id)
    }

    /// «Собрать файлы…»: часть под курсором и следующие за ней. Сначала вопрос:
    /// он называет собранный файл, и задача в очередь уходит только по «да» —
    /// как удаление, сборка пишет на диск и молча этого не делает.
    pub fn join_parts_here(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if tn_fs::part_index(entry.path()).is_none() {
            return Outcome::Error("not-a-part".to_string());
        }
        let shot = match ops::snapshot(entry.path()) {
            Ok(shot) if !shot.is_symlink && !shot.is_dir => shot,
            Ok(_) => return Outcome::Error("not-a-file".to_string()),
            Err(error) => return Outcome::Error(error.wire()),
        };
        let output = tn_fs::split::base_of_part(&shot.path)
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| shot.path.display().to_string());
        self.join_target = Some(shot);
        self.dialog_open(Dialog::confirm(
            ConfirmAction::JoinFiles,
            &[output],
        ))
    }

    /// Сборка по подтверждённому снимку: журнал намерения и задача в очередь.
    pub(crate) fn enqueue_join(&mut self, shot: tn_fs::ops::Snapshot) -> Outcome {
        let path = shot.path.clone();
        let output = tn_fs::split::base_of_part(&path);
        let journal = self.journal_intent(
            "join",
            std::slice::from_ref(&path),
            output.as_deref(),
            false,
        );
        // Источники — все части ряда: пред-замер по одной первой части занижал итог
        // прогресса сборки в разы.
        let mut sources = vec![path.clone()];
        if let Some(base) = tn_fs::split::base_of_part(&path) {
            let mut index = 2usize;
            while index <= 10_000 {
                let part = tn_fs::split::part_path(&base, index);
                if std::fs::symlink_metadata(&part).is_ok() {
                    sources.push(part);
                    index += 1;
                } else {
                    break;
                }
            }
        }
        let id = self
            .jobs
            .enqueue_report("join", sources, jobs::ReportWork::Join(shot));
        self.link_journal(id, journal);
        Outcome::Queued(id)
    }

    /// «Изменить атрибуты…»: показать текущие права в поле.
    pub fn ask_attributes(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        // У ссылки своих прав нет: `chmod` идёт по ссылке и меняет чужой файл. Отказ — до диалога,
        // С объяснением, а не «применил как понял» (`FS-SAFETY.md` §7).
        if tn_fs::link::is_symlink(entry.path()) {
            return Outcome::Error(
                tn_fs::FsError::SymlinkAttributes {
                    path: entry.path().to_path_buf(),
                }
                .wire(),
            );
        }
        let shot = match ops::snapshot(entry.path()) {
            Ok(shot) if !shot.is_symlink => shot,
            Ok(_) => {
                return Outcome::Error(
                    tn_fs::FsError::SymlinkAttributes {
                        path: entry.path().to_path_buf(),
                    }
                    .wire(),
                );
            }
            Err(error) => return Outcome::Error(error.wire()),
        };
        // Связать показанные права с выбранным снимком и не показывать подменённую запись.
        let current = match tn_fs::attributes::current_text(entry.path()) {
            Ok(text) => text,
            Err(error) => return Outcome::Error(error.wire()),
        };
        if !shot.still_same() {
            return Outcome::Error(
                tn_fs::FsError::ElementChanged {
                    path: entry.path().to_path_buf(),
                }
                .wire(),
            );
        }
        self.attributes_target = Some(shot);
        self.dialog_open(Dialog::attributes(
            &entry.path().display().to_string(),
            &current,
        ))
    }

    /// Применить строку диалога к элементу под курсором: права (`rwxr-xr-x` / `755`)
    /// на Unix, атрибуты (`r-sa`) на Windows.
    pub fn apply_attributes(&mut self, text: &str) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        match tn_fs::attributes::apply_text(entry.path(), text) {
            Ok(()) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "attributes",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    pub(crate) fn attributes_from_dialog(
        &mut self,
        text: &str,
        shot: Option<tn_fs::ops::Snapshot>,
    ) -> Outcome {
        let Some(shot) = shot else {
            return Outcome::Error("attributes-selection-unavailable".to_string());
        };
        match tn_fs::attributes::apply_text_confirmed(&shot, text) {
            Ok(()) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "attributes",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => {
                self.refresh_both();
                Outcome::Error(error.wire())
            }
        }
    }

    /// Вопрос о создании ярлыка: будущий ярлык и цель названы до записи.
    /// Протокольная дверь `create_shortcut_here` остаётся без вопроса.
    pub fn ask_shortcut(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Parent {
            return Outcome::Error("nothing-selected".to_string());
        }
        let shot = match ops::snapshot(entry.path()) {
            Ok(shot) => shot,
            Err(error) => return Outcome::Error(error.wire()),
        };
        let destination = self.pane(self.active.other()).location().to_path_buf();
        let link = destination.join(tn_fs::shortcut_name(&shot.path));
        self.shortcut_target = Some(shot.clone());
        self.dialog_open(Dialog::shortcut(
            &shot.path.display().to_string(),
            &link.display().to_string(),
            &destination.to_string_lossy(),
        ))
    }

    /// Создание ярлыка по подтверждённому снимку: элемент сверяется заново.
    pub(crate) fn create_shortcut_from_dialog(
        &mut self,
        shot: &tn_fs::ops::Snapshot,
        destination: &Path,
    ) -> Outcome {
        if !shot.still_same() {
            return Outcome::Error(tn_fs::FsError::ElementChanged {
                path: shot.path.clone(),
            }
            .wire());
        }
        match tn_fs::create_shortcut(&shot.path, destination) {
            Ok(_) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "shortcut",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    /// «Создать ярлык…» без вопроса (протокольная дверь): ярлык на файл под курсором
    /// кладётся в другую панель (так это делает TC: ярлык виден рядом с целью,
    /// когда панели в одном месте).
    pub fn create_shortcut_here(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let Some(entry) = self.pane(self.active).cursor_entry().cloned() else {
            return Outcome::Error("empty-pane".to_string());
        };
        if entry.kind() == EntryKind::Parent {
            return Outcome::Error("nothing-selected".to_string());
        }
        let other = self.active.other();
        let destination = self.pane(other).location().to_path_buf();
        match tn_fs::create_shortcut(entry.path(), &destination) {
            Ok(link) => {
                self.refresh_both();
                self.last_op = Some(LastOp {
                    kind: "shortcut",
                    report: OpReport {
                        files: 1,
                        ..OpReport::default()
                    },
                });
                let _ = link;
                Outcome::Done
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    /// `Alt+Enter`: окно свойств элемента под курсором (`UI.md` §5: одно окно на показ и правку).
    /// Метаданные снимает `tn_fs::properties`, биты — `tn_fs::attributes`, строки собираются здесь:
    /// что из них видно на этой платформе, решает окно. После записи окно перечитывается, а не
    /// закрывается.
    pub fn show_properties(&mut self) -> Outcome {
        let mut targets = self.selection(self.active);
        if targets.is_empty() {
            // Строка `..` — не «ничего не выбрано»: это сам текущий каталог. TC и Far на «Свойствах» в `..`
            // показывают свойства каталога, где стоишь; у нас выходило `error: empty-pane` на ровном месте
            // (это ловил `scripts/smoke.sh`: курсор после входа в панель — на `..`).
            let pane = self.pane(self.active);
            if pane
                .cursor_entry()
                .is_some_and(|entry| entry.kind() == EntryKind::Parent)
            {
                targets.push(pane.location().to_path_buf());
            }
        }
        if targets.is_empty() {
            return Outcome::Error("empty-pane".to_string());
        }
        let mut objects = Vec::with_capacity(targets.len());
        let mut snapshots = Vec::with_capacity(targets.len());
        for path in &targets {
            let shot = match tn_fs::ops::snapshot(path) {
                Ok(shot) => shot,
                Err(error) => return Outcome::Error(error.wire()),
            };
            match tn_fs::properties::read_properties(path) {
                Ok(props) => objects.push(props),
                Err(error) => return Outcome::Error(error.wire()),
            }
            if !shot.still_same() {
                return Outcome::Error(
                    tn_fs::FsError::ElementChanged { path: path.clone() }.wire(),
                );
            }
            snapshots.push(shot);
        }
        let title = match targets.as_slice() {
            [path] => path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string()),
            _ => format!("{} объектов", targets.len()),
        };
        let marks: Vec<String> = targets
            .iter()
            .map(|path| {
                if self.pane(self.active).is_marked(path) {
                    "да".to_string()
                } else {
                    "нет".to_string()
                }
            })
            .collect();
        let filter = self.pane(self.active).filter().to_string();
        let rows = properties_rows(&objects, &targets, &marks, &filter);
        self.properties_targets = targets.clone();
        self.properties_snapshots = snapshots;
        self.dialog_open(Dialog::properties(
            &title,
            rows,
            Some(targets[0].display().to_string()),
        ))
    }

    /// «Применить» в свойствах: пишем тронутое и перечитываем окно. Окно не закрывается — человек
    /// видит, что стало. Ошибка записи возвращается кодом ОС (`FsError::wire`), а галочки остаются
    /// как были: иначе неясно, что именно не записалось.
    pub(crate) fn apply_properties(
        &mut self,
        dialog: &Dialog,
        targets: &[PathBuf],
        snapshots: &mut Vec<tn_fs::ops::Snapshot>,
    ) -> Outcome {
        if !dialog.dirty() {
            return Outcome::Error("nothing-to-apply".to_string());
        }
        if targets.is_empty() || targets.len() != snapshots.len() {
            return Outcome::Error(
                "снимок свойств недоступен; откройте свойства заново".to_string(),
            );
        }
        for shot in snapshots.iter() {
            if !shot.still_same() {
                return Outcome::Error(
                    tn_fs::FsError::ElementChanged {
                        path: shot.path.clone(),
                    }
                    .wire(),
                );
            }
        }
        // Сперва собираем патчи для всех — и только потом пишем. Отказ на разборе
        // даты не должен оставить первый файл изменённым, а третий нет.
        let mut patches = Vec::with_capacity(targets.len());
        for path in targets.iter() {
            match patch_for(path, dialog.rows()) {
                Ok(patch) => patches.push(patch),
                Err(code) => return Outcome::Error(code),
            }
        }
        let total = targets.len();
        let mut failed = 0usize;
        let mut first_error = None;
        // После любой попытки часть пачки могла измениться. Повторная запись по старому
        // окну запрещена: даже ошибку отдельного шага нельзя считать отсутствием эффекта.
        // Снимки забираем в локальный список целиком: `snapshots` остаётся пустым для
        // окна, а пара «патч → снимок» ниже ещё нужна — до первой записи.
        let shots = std::mem::take(snapshots);
        for (patch, shot) in patches.iter().zip(&shots) {
            let result = tn_fs::attributes::apply_patch_confirmed(shot, patch);
            if let Err(error) = result {
                failed += 1;
                first_error.get_or_insert_with(|| error.wire());
            }
        }
        match first_error {
            // Хоть один отказ — окно не врёт: код в ответ, галочки на месте.
            Some(error) => Outcome::Error(format!(
                "{error}; не полностью применено {failed} из {total}; часть изменений могла выполниться; откройте свойства заново"
            )),
            None => self.show_properties(),
        }
    }

    /// Счётчики кэша превью: сколько показов взяли готовое, сколько пересчитали.
    /// То же число печатает `state.preview` — окно и протокол видят одно.
    pub fn preview_stats(&self) -> tn_core::preview::PreviewStats {
        self.preview_cache.stats()
    }

    /// Открыто ли окно текста: кегль и перенос относятся к нему, а не к панели.
    pub(crate) fn has_text_window(&self) -> bool {
        self.viewer.is_some() || self.editor.is_some()
    }

    /// Кегль текста в процентах: его читает и окно, и протокол (`state`).
    pub fn zoom_percent(&self) -> u16 {
        self.text_zoom
    }

    /// Перенос длинных строк: состояние окна, а не файла.
    pub fn wrap_enabled(&self) -> bool {
        self.text_wrap
    }

    /// Шаг кегля — `Ctrl+=`/`Ctrl+-` и `Ctrl+колесо` в окне. На границе (50 % и 200 %) шаг ничего не
    /// меняет и отвечает ошибкой: молчание читалось бы как «клавиша не работает»; `zoom_step` не
    /// выпускает за границы, чем бы его ни крутили.
    pub fn zoom_by(&mut self, delta: isize) -> Outcome {
        if !self.has_text_window() {
            return Outcome::Error("no-text-window".to_string());
        }
        let next = zoom_step(self.text_zoom, delta);
        if next == self.text_zoom {
            return Outcome::Error(format!("zoom-limit: {}%", self.text_zoom));
        }
        self.text_zoom = next;
        Outcome::Done
    }

    /// Кегль обратно к 100 %: `Ctrl+0`.
    pub fn zoom_reset(&mut self) -> Outcome {
        if !self.has_text_window() {
            return Outcome::Error("no-text-window".to_string());
        }
        self.text_zoom = TEXT_ZOOM_DEFAULT;
        Outcome::Done
    }

    /// Показ невидимых символов: одно состояние на оба окна (`F4-19`). Дверь есть у обоих
    /// окон — как у переноса и кегля; кнопка полосы правки — `F4-18`.
    pub fn specials_set(&mut self, on: bool) -> Outcome {
        if !self.has_text_window() {
            return Outcome::Error("no-text-window".to_string());
        }
        self.text_specials = on;
        Outcome::Done
    }

    /// Переключатель показа невидимых символов: `type specials toggle`.
    pub fn specials_toggle(&mut self) -> Outcome {
        self.specials_set(!self.text_specials)
    }

    /// `Alt+Z` и кнопка «перенос» в шапке — одно и то же действие.
    /// Бумага окон `F3`/`F4` — по кругу `System → Dark → Light → System` (`Ctrl+Shift+D`,
    /// пункт «Вид» в меню окна). Общая на оба окна, как кегль: окно не держит свой фон.
    pub fn cycle_text_paper(&mut self) -> Outcome {
        let paper = self.text_paper.next();
        self.set_text_paper(paper)
    }

    /// Бумага по имени: одна дверь для протокола (`view paper dark`), меню и клавиши.
    pub fn set_text_paper(&mut self, paper: tn_core::textwin::TextPaper) -> Outcome {
        self.text_paper = paper;
        Outcome::Done
    }

    /// Какая бумага выбрана: её читают окно (фон), `state` и шапка.
    pub fn text_paper(&self) -> tn_core::textwin::TextPaper {
        self.text_paper
    }

    /// Режим чтения: включить/выключить. Включая, запоминаем прежний перенос и включаем его
    /// принудительно (в узкой колонке длинная строка иначе уезжает за край); выключая —
    /// возвращаем то, что было. Одно состояние на оба окна.
    pub fn set_reading_mode(&mut self, on: bool) -> Outcome {
        if self.reading_mode == on {
            return Outcome::Done;
        }
        if !self.has_text_window() {
            return Outcome::Error("no-text-window".to_string());
        }
        self.reading_mode = on;
        if on {
            self.reading_wrap_was = Some(self.text_wrap);
            if !self.text_wrap {
                return self.wrap_toggle();
            }
        } else if let Some(was) = self.reading_wrap_was.take()
            && was != self.text_wrap
        {
            return self.wrap_toggle();
        }
        Outcome::Done
    }

    /// Переключатель режима чтения (`F11`).
    pub fn toggle_reading_mode(&mut self) -> Outcome {
        self.set_reading_mode(!self.reading_mode)
    }

    pub fn reading_mode(&self) -> bool {
        self.reading_mode
    }

    pub fn wrap_toggle(&mut self) -> Outcome {
        if !self.has_text_window() {
            return Outcome::Error("no-text-window".to_string());
        }
        self.text_wrap = !self.text_wrap;
        // Перенос включили — сдвиг по горизонтали обнуляется: иначе окно
        // показывало бы середину строки, которая уже сломана по краю.
        // Обнуляется у **обоих** окон: у правки сдвиг теперь тоже есть.
        if self.text_wrap {
            if let Some(viewer) = self.viewer.as_mut() {
                viewer.text_window_mut().set_hscroll(0);
            }
            if let Some(editor) = self.editor.as_mut() {
                editor.text_window_mut().set_hscroll(0);
            }
        }
        Outcome::Done
    }

    /// `Ctrl+F`: форма поиска по открытому тексту. Одна форма на просмотр и правку: человек ищет
    /// текст, а не «текст в окне номер два». Запрос помнится — второй `Ctrl+F` открывается с прошлым.
    pub fn open_find(&mut self) -> Outcome {
        let query = self.last_query();
        let _ = self.dialog_open(tn_core::dialog::Dialog::find_text(&query));
        Outcome::Done
    }

    /// Запрос прошлого поиска: свой у правки, свой у просмотра.
    pub(crate) fn last_query(&self) -> String {
        if let Some(editor) = self.editor.as_ref() {
            return editor.query().to_string();
        }
        self.viewer
            .as_ref()
            .map(|viewer| viewer.query().to_string())
            .unwrap_or_default()
    }

    // Правка (F4)

    // Возможности редактора из первой версии (F4)

    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.clipboard.as_ref()
    }

    /// `Ctrl+C` / `Ctrl+X`: в буфер идёт то, что отмечено, иначе строка под курсором.
    pub fn clipboard_set(&mut self, cut: bool) -> Outcome {
        let side = self.active;
        let paths = self.selection(side);
        if paths.is_empty() {
            self.clipboard = None;
            self.clipboard_confirmed = None;
            return Outcome::Error("nothing-selected".to_string());
        }
        let confirmed = match confirm_all(&paths) {
            Ok(confirmed) => confirmed,
            Err(error) => return Outcome::Error(error.wire()),
        };
        self.clipboard = Some(Clipboard { paths, cut });
        self.clipboard_confirmed = Some(confirmed);
        Outcome::Done
    }

    /// Опция «проверить после записи»: `off`, `size`, `crc32`, `sha256`. Действует на
    /// задачи, поставленные после переключения, — уже идущая копия не меняет правила на ходу.
    pub fn set_verify(&mut self, name: &str) -> Outcome {
        let Some(mode) = tn_fs::ops::VerifyMode::parse(name) else {
            return Outcome::Error(format!("unknown-verify: {name}"));
        };
        self.verify = mode;
        self.jobs.set_verify(mode);
        Outcome::Done
    }

    /// Текущая опция — для строки статуса и протокола.
    pub fn verify_mode(&self) -> tn_fs::ops::VerifyMode {
        self.verify
    }

    /// Индекс текущего режима проверки для строки диалога передачи (`0..4`):
    /// диалог открывается с сессионной ступени, дальше — только его выбор.
    pub(crate) fn verify_mode_index(&self) -> usize {
        match self.verify {
            tn_fs::ops::VerifyMode::Off => 0,
            tn_fs::ops::VerifyMode::Size => 1,
            tn_fs::ops::VerifyMode::SizeCrc32 => 2,
            tn_fs::ops::VerifyMode::SizeSha256 => 3,
        }
    }

    /// **Следующая ступень проверки из окна**: `off → size → crc32 → sha256`.
    ///
    /// Дверь `verify <имя>` называет режим словом; клавиша, у которой нет поля ввода, двигает
    /// по кругу. Дорога одна: `set_verify` пишет выбор и в оболочку, и в очередь, поэтому
    /// `state.transfer.verify` показывает то же, что сработает для следующей копии.
    pub fn cycle_verify(&mut self) -> Outcome {
        let next = self.verify.next();
        self.set_verify(next.id())
    }

    pub fn clipboard_clear(&mut self) -> Outcome {
        self.clipboard = None;
        self.clipboard_confirmed = None;
        Outcome::Done
    }

    /// `Ctrl+V`: вставка в текущий каталог активной панели.
    pub fn paste(&mut self, policy: ConflictPolicy) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let Some(clipboard) = self.clipboard.clone() else {
            return Outcome::Error("clipboard-empty".to_string());
        };
        let Some(confirmed) = self.clipboard_confirmed.clone() else {
            return Outcome::Error("clipboard-selection-unavailable".to_string());
        };
        if confirmed.len() != clipboard.paths.len()
            || confirmed
                .iter()
                .zip(&clipboard.paths)
                .any(|(item, path)| item.path.as_path() != path.as_path())
        {
            return Outcome::Error("clipboard-selection-unavailable".to_string());
        }
        let destination = self.pane(side).location().to_path_buf();
        let outcome = self.run_transfer_confirmed(
            if clipboard.cut {
                "cut-paste"
            } else {
                "copy-paste"
            },
            clipboard.cut,
            confirmed,
            destination,
            policy,
            false,
            None,
            self.verify,
        );
        // Буфер сдвигается не здесь, а когда задача кончится (`drain_jobs`):
        // вставка теперь идёт в очереди, и «уже прошло» в этот момент ещё неправда.
        outcome
    }

    /// `Ctrl+V` из окна: сначала вопрос — что вставляем и куда; задача — по «да».
    /// Протокольная дверь `paste` остаётся без вопроса (подтверждение — сама команда).
    pub fn ask_paste(&mut self) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let Some(clipboard) = self.clipboard.clone() else {
            return Outcome::Error("clipboard-empty".to_string());
        };
        let Some(confirmed) = self.clipboard_confirmed.clone() else {
            return Outcome::Error("clipboard-selection-unavailable".to_string());
        };
        if confirmed.len() != clipboard.paths.len()
            || confirmed
                .iter()
                .zip(&clipboard.paths)
                .any(|(item, path)| item.path.as_path() != path.as_path())
        {
            return Outcome::Error("clipboard-selection-unavailable".to_string());
        }
        let destination = self.pane(side).location().to_path_buf();
        let names: Vec<String> = clipboard
            .paths
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        self.pending_paste = Some((confirmed, clipboard.cut));
        self.dialog_open(Dialog::paste(
            clipboard.cut,
            &names,
            &destination.to_string_lossy(),
        ))
    }

    pub fn last_op(&self) -> Option<&LastOp> {
        self.last_op.as_ref()
    }

    /// `F5`/`F6`: открыть диалог копирования или перемещения в каталог неактивной панели.
    pub fn ask_transfer(&mut self, moving: bool) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let sources = self.selection(side);
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let destination = self.destination_dir(side);
        // Вопрос называет, что именно переносится: полные пути источников.
        let names: Vec<String> = sources.iter().map(|path| path.display().to_string()).collect();
        self.pending_transfer = Some(sources);
        let outcome = self.dialog_open(Dialog::transfer(
            moving,
            &names,
            &destination.to_string_lossy(),
        ));
        let verify = self.verify_mode_index();
        if let Some(dialog) = self.dialog_mut() {
            dialog.set_transfer_verify(verify);
        }
        outcome
    }

    pub fn copy_selection(&mut self, policy: ConflictPolicy) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let sources = self.selection(side);
        let destination = self.destination_dir(side);
        self.transfer("copy", &sources, &destination, policy, false)
    }

    pub fn move_selection(&mut self, policy: ConflictPolicy) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let sources = self.selection(side);
        let destination = self.destination_dir(side);
        self.transfer("move", &sources, &destination, policy, true)
    }

    /// Удаление по выбранному прямо сейчас: подтверждение берётся **здесь**, в момент выбора, потому
    /// что пока открыт вопрос «удалить?» или задача ждёт очереди, по тому же пути может оказаться
    /// Другой файл (`FS-SAFETY.md` §3).
    pub fn delete_selection(&mut self, mode: DeleteMode) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let sources = self.selection(self.active);
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        match confirm_all(&sources) {
            Ok(targets) => self.delete_exact(targets, mode),
            Err(error) => {
                self.stats.errors += 1;
                self.refresh_both();
                Outcome::Error(error.wire())
            }
        }
    }

    /// Начать поиск одинаковых файлов по содержимому. Кандидаты — файлы активной
    /// панели (её список и её размеры, без обхода дерева): отчёт отвечает про то, что человек
    /// видит, а не про весь диск.
    pub fn find_duplicates(&mut self, confirm: tn_fs::dupes::Confirm) -> Outcome {
        let paths: Vec<PathBuf> = self
            .pane(self.active)
            .rows()
            .iter()
            .filter(|entry| entry.kind() == tn_core::EntryKind::File && !entry.is_hidden())
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if paths.is_empty() {
            return Outcome::Error("nothing-to-compare".to_string());
        }
        let cache = std::mem::take(&mut self.dupe_cache);
        let id = self.jobs.enqueue_dupes(paths, confirm, cache);
        Outcome::Queued(id)
    }

    /// Последний отчёт об одинаковых файлах — для строки статуса и протокола.
    pub fn duplicate_report(&self) -> Option<&tn_fs::dupes::DupeReport> {
        self.dupes.as_ref()
    }

    /// Удаление по отчёту временно остановлено: старый отчёт не подтверждает наличие и содержимое
    /// оставляемой копии. Возобновление требует фоновой перепроверки.
    pub fn remove_duplicates(&mut self, targets: &[PathBuf]) -> Outcome {
        if targets.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let Some(report) = self.dupes.clone() else {
            return Outcome::Error("no-dupes-report".to_string());
        };
        // Каждый путь обязан быть в отчёте: иначе это обычное удаление, и пусть идёт обычной дверью.
        for target in targets {
            let Some(group) = report
                .groups
                .iter()
                .find(|group| group.members.iter().any(|member| member.path == *target))
            else {
                return Outcome::Error(format!("not-in-report: {}", target.display()));
            };
            if group
                .members
                .iter()
                .any(|member| member.path == *target && member.same_link)
            {
                // «Та же ссылка» — не дубликат: удаление одного имени ничего не освободит.
                return Outcome::Error(format!("same-link: {}", target.display()));
            }
            let left = group
                .members
                .iter()
                .filter(|member| !member.same_link && !targets.contains(&member.path))
                .count();
            if left == 0 {
                return Outcome::Error(format!("last-copy: {}", target.display()));
            }
        }
        // Пути и снимки из старого отчёта не доказывают, что другая копия ещё существует и
        // содержит те же байты. Перепроверка больших файлов нужна в рабочем потоке, а не здесь.
        // До её появления отказываем, не изменяя ни файлы, ни отчёт.
        Outcome::Error(
            "dupes-removal-unavailable: требуется фоновая перепроверка копий".to_string(),
        )
    }

    /// Что лежит в системной корзине. Недоступная корзина — отказ с причиной, а не
    /// пустой список: «вернуть нельзя» и «там ничего нет» — разные факты.
    pub fn trash_items(&mut self) -> Result<Vec<tn_fs::trashcan::TrashedItem>, tn_fs::FsError> {
        tn_fs::trashcan::list()
    }

    /// Поставить возврат выбранных записей корзины в общую очередь. Worker получает
    /// штатный `Control`, поэтому пользователь может отменить остаток между записями.
    pub fn queue_trash_restore_selected(
        &mut self,
        targets: &[tn_fs::trashcan::RestoreTarget],
        dialog: bool,
    ) -> Outcome {
        if targets.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let sources = targets
            .iter()
            .filter_map(|target| match target {
                tn_fs::trashcan::RestoreTarget::Path(path) => Some(path.clone()),
                tn_fs::trashcan::RestoreTarget::Id(_) => None,
            })
            .collect();
        let id = self.jobs.enqueue_report(
            "trash-restore",
            sources,
            jobs::ReportWork::TrashRestore {
                targets: targets.to_vec(),
                dialog,
            },
        );
        Outcome::Queued(id)
    }

    /// Синхронная дверь совместимости для прямых callers; GUI и headless используют
    /// `queue_trash_restore_selected`. Замена назначения не делается: занятое имя — отказ `occupied`,
    /// а не «перезапишем и посмотрим» (`FS-SAFETY.md` §7). `.trashinfo` сверяется с местом возврата.
    pub fn trash_restore(
        &mut self,
        targets: &[PathBuf],
    ) -> Result<tn_fs::trashcan::RestoreReport, tn_fs::FsError> {
        let selectors = targets
            .iter()
            .cloned()
            .map(tn_fs::trashcan::RestoreTarget::Path)
            .collect::<Vec<_>>();
        self.trash_restore_selected(&selectors)
    }

    /// Та же дверь возврата, но с выбором конкретной записи по ID (`A17/A18/A15`).
    pub fn trash_restore_selected(
        &mut self,
        targets: &[tn_fs::trashcan::RestoreTarget],
    ) -> Result<tn_fs::trashcan::RestoreReport, tn_fs::FsError> {
        // Дверь синхронная и короткая: отменять посреди некому, токен пустой. У долгих операций
        // отмена своя (очередь), и это видно по `left` в отчёте.
        let report = tn_fs::trashcan::restore_selected(targets, &tn_fs::ops::CancelToken::new())?;
        // Панели показывают то, что стало с диском: вернувшийся файл появляется сам.
        self.refresh_both();
        Ok(report)
    }

    /// Удаление по готовым подтверждениям: их снял либо выбор, либо вопрос об удалении.
    /// Расхождение — отказ `element-changed`, ничего не удалено. У каталога сверяется всё дерево:
    /// файл, появившийся внутри после вопроса, тоже не должен исчезнуть без спроса.
    pub fn delete_exact(&mut self, targets: Vec<tn_fs::Confirmed>, mode: DeleteMode) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        self.run_delete_confirmed(targets, mode)
    }

    pub fn create_dir_here(&mut self, name: &str) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let dir = self.pane(side).location().to_path_buf();
        let result = ops::create_dir(&dir, name);
        self.after_change(
            "mkdir",
            result.map(|path| {
                let report = OpReport {
                    dirs: 1,
                    created: vec![path.clone()],
                    ..OpReport::default()
                };
                (path, report)
            }),
        )
    }

    pub fn create_file_here(&mut self, name: &str) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        let dir = self.pane(side).location().to_path_buf();
        let result = ops::create_file(&dir, name);
        self.after_change(
            "touch",
            result.map(|path| {
                let report = OpReport {
                    files: 1,
                    created: vec![path.clone()],
                    ..OpReport::default()
                };
                (path, report)
            }),
        )
    }

    /// Форма действует на показанный при открытии объект, даже если курсор сдвинулся.
    pub(crate) fn rename_from_dialog(
        &mut self,
        new_name: &str,
        shot: Option<tn_fs::ops::Snapshot>,
    ) -> Outcome {
        let Some(shot) = shot else {
            return Outcome::Error("rename-selection-unavailable".to_string());
        };
        let is_dir = shot.is_dir;
        let result = ops::rename_in_place_os_checked(&shot, std::ffi::OsStr::new(new_name));
        if result.is_err() {
            self.refresh_both();
        }
        let from = shot.path;
        let outcome = self.after_change(
            "rename",
            result.map(|path| {
                let report = OpReport {
                    files: usize::from(!is_dir),
                    dirs: usize::from(is_dir),
                    moved: vec![(from, path.clone())],
                    ..OpReport::default()
                };
                (path, report)
            }),
        );
        outcome
    }

    pub fn rename_cursor(&mut self, new_name: &str) -> Outcome {
        if self.dialog_blocks() {
            return Outcome::Error("dialog-open".to_string());
        }
        let side = self.active;
        if self
            .pane(side)
            .cursor_entry()
            .is_some_and(|entry| entry.kind() == EntryKind::Parent)
        {
            return Outcome::Error("nothing-selected".to_string());
        }
        let Some(path) = self.pane(side).cursor_path().map(Path::to_path_buf) else {
            return Outcome::Error("empty-pane".to_string());
        };
        let is_dir = self
            .pane(side)
            .cursor_entry()
            .is_some_and(|entry| entry.is_dir());
        let result = ops::rename_in_place(&path, new_name);
        // Даже ошибка после системного переименования может означать частичный эффект.
        if result.is_err() {
            self.refresh_both();
        }
        let from = path.clone();
        self.after_change(
            "rename",
            result.map(|path| {
                let report = OpReport {
                    files: usize::from(!is_dir),
                    dirs: usize::from(is_dir),
                    moved: vec![(from.clone(), path.clone())],
                    ..OpReport::default()
                };
                (path, report)
            }),
        )
    }

    // Диалоги
}

/// Подтвердить к удалению весь набор: по одному элементу — снимок записи, по каталогу — ещё и дерево.
pub(crate) fn confirm_all(
    paths: &[std::path::PathBuf],
) -> Result<Vec<tn_fs::Confirmed>, tn_fs::FsError> {
    let mut targets = Vec::with_capacity(paths.len());
    for path in paths {
        targets.push(tn_fs::confirm(path)?);
    }
    Ok(targets)
}

/// Файлы из `.sfv` как источники задачи проверки: знаменатель прогресса обязан
/// считаться по ним, а не по списку. Список не прочитался/пуст — источник один, сам список.
fn verify_sources(list: &Path) -> Vec<PathBuf> {
    let fallback = || vec![list.to_path_buf()];
    let text = match tn_fs::ops::read_regular_text_bounded(list, 16 * 1024 * 1024) {
        Ok(text) => text,
        Err(_) => return fallback(),
    };
    let base = list
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let paths: Vec<PathBuf> = tn_fs::digest::parse_sfv(&text)
        .into_iter()
        .map(|entry| base.join(entry.name))
        .collect();
    if paths.is_empty() {
        fallback()
    } else {
        paths
    }
}
