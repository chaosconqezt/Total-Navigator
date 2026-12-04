//! Раскладка, история, диски, списки, поиск, ветка. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    /// Раскладка панелей — для вида и протокола.
    pub fn layout(&self) -> LayoutState {
        self.layout
    }

    pub fn sync_dirs(&self) -> bool {
        self.sync_dirs
    }

    pub fn watching(&self) -> bool {
        self.watching
    }

    pub fn exclude_list(&self) -> bool {
        self.exclude_list
    }

    pub fn branch_selected(&self) -> bool {
        self.branch_selected
    }

    /// Опрос каталогов: если изменился отпечаток — панель перечитывается. Работает только при
    /// включённом слежении: без него никто не опрашивает диск, и это видно в `state` (`watching`).
    pub fn poll_dirs(&mut self) -> bool {
        if !self.watching {
            return false;
        }
        let mut reloaded = false;
        for side in [Side::Left, Side::Right] {
            let path = self.pane(side).location().to_path_buf();
            let changed = match self.watch_stamps[side.index()].as_ref() {
                Some(stamp) => stamp.changed(),
                None => true,
            };
            if changed {
                self.watch_stamps[side.index()] = Some(DirStamp::take(&path));
                let _ = self.load(side, &path, false);
                reloaded = true;
            }
        }
        reloaded
    }

    /// «История каталогов»: список путей панели, свежие сверху. Без прореживания (`Alt+Shift+↓`)
    /// порядок тот же, но с повторами: наша история и так не схлопывает одинаковые пути, поэтому
    /// отличие только в подписи — это записано в `docs/KEYS.md`.
    pub fn open_history(&mut self, all: bool) -> Outcome {
        let items = self.history_items(all);
        if items.is_empty() {
            return Outcome::Error("history-empty".to_string());
        }
        let title = if all {
            "История каталогов (вся)"
        } else {
            "История каталогов"
        };
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick(title, items, None))
    }

    /// Строки меню истории: путь от свежего к старому. Текущий каталог помечен
    /// `*` — иначе непонятно, где человек стоит, а `Enter` на этой строке
    /// выглядит как «ничего не произошло».
    pub fn history_items(&self, all: bool) -> Vec<String> {
        let current = self.pane(self.active).location().to_path_buf();
        self.pane(self.active)
            .history_list(all)
            .into_iter()
            .map(|path| {
                let text = path.display().to_string();
                if path == current {
                    format!("* {text}")
                } else {
                    text
                }
            })
            .collect()
    }

    /// «Цепочки навигации»: предки текущего каталога от корня к нему.
    pub fn open_chains(&mut self) -> Outcome {
        let path = self.pane(self.active).location().to_path_buf();
        let mut items: Vec<String> = path
            .ancestors()
            .map(|ancestor| ancestor.display().to_string())
            .collect();
        items.reverse();
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick("Цепочки навигации", items, None))
    }

    /// Подписи дисков в том же порядке, что у меню `Alt+F1`.
    pub fn drive_labels(&self) -> Vec<String> {
        Self::drives()
            .iter()
            .map(|drive| tn_fs::drive_label(drive))
            .collect()
    }

    /// «Выбрать диск» (`Alt+F1`/`Alt+F2`): список дисков для названной панели. Диск текущей панели
    /// помечен `* ` — иначе список выглядит одинаково для обеих и непонятно, откуда человек уходит.
    pub fn open_drives(&mut self, side: Side) -> Outcome {
        let drives = Self::drives();
        let current = self.pane(side).location().to_path_buf();
        let here = tn_fs::root_of(&current, &drives);
        let items: Vec<String> = drives
            .iter()
            .enumerate()
            .map(|(index, drive)| {
                let label = tn_fs::drive_label(drive);
                if Some(index) == here {
                    format!("* {label}")
                } else {
                    label
                }
            })
            .collect();
        self.open_pick_for(side, "Выбор диска", items)
    }

    /// Список выбора, который уводит **названную** панель (`GoToSide`). Отдельный вход нужен и
    /// протоколу, и тестам: подставить свои строки дешевле, чем изображать настоящие диски.
    pub fn open_pick_for(&mut self, side: Side, title: &str, items: Vec<String>) -> Outcome {
        if items.is_empty() {
            return Outcome::Error("pick-empty".to_string());
        }
        self.pending_pick = Some(PickAction::GoToSide(side));
        self.dialog_open(Dialog::pick(title, items, None))
    }

    /// «Избранные каталоги»: первая строка — добавить текущий каталог.
    pub fn open_favorites(&mut self) -> Outcome {
        let mut items = vec!["＋ добавить текущий каталог".to_string()];
        items.extend(self.favorites.iter().map(|path| path.display().to_string()));
        self.pending_pick = Some(PickAction::GoTo);
        self.dialog_open(Dialog::pick("Избранные каталоги", items, None))
    }

    /// Список избранного — для протокола и `state`.
    pub fn favorites(&self) -> &[PathBuf] {
        &self.favorites
    }

    /// Что делать с выбранной строкой списка.
    pub(crate) fn apply_pick(&mut self, dialog: &Dialog) -> Outcome {
        let Some(chosen) = dialog.picked().map(str::to_string) else {
            return Outcome::Error("pick-empty".to_string());
        };
        let action = self.pending_pick.take().unwrap_or(PickAction::GoTo);
        match action {
            PickAction::GoTo => {
                // Первая строка избранного — команда, а не путь.
                if chosen.starts_with('＋') {
                    let path = self.pane(self.active).location().to_path_buf();
                    if !self.favorites.contains(&path) {
                        self.favorites.push(path);
                    }
                    return Outcome::Done;
                }
                // Пометка `* ` — для глаз: в путь она не входит.
                let chosen = chosen.strip_prefix("* ").unwrap_or(chosen.as_str());
                self.navigate(self.active, &PathBuf::from(chosen))
            }
            PickAction::GoToSide(side) => {
                let chosen = chosen.strip_prefix("* ").unwrap_or(chosen.as_str());
                let path = PathBuf::from(chosen);
                // Диск — это каталог: если его нет, честно говорим, а не уходим
                // в пустоту (диск мог отключиться между списком и выбором).
                if !path.is_dir() {
                    return Outcome::Error(format!("no-drive: {}", path.display()));
                }
                self.navigate(side, &path)
            }
            PickAction::SearchHit => {
                // Строка списка — `путь` или `путь:12: текст`. Ищем попадание по
                // самой строке: путь может содержать `:`, поэтому не режем по нему.
                let path = self
                    .search_items()
                    .into_iter()
                    .find(|(item, _)| *item == chosen)
                    .map(|(_, path)| path);
                let Some(path) = path else {
                    return Outcome::Error("search-hit-unknown".to_string());
                };
                let dir = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.search.root.clone());
                let outcome = self.navigate(self.active, &dir);
                self.pane_mut(self.active).set_cursor_to_path(&path);
                outcome
            }
            // Сохранённые запросы: строка списка — `имя — маска @ корень`.
            PickAction::SavedQuery => self.saved_query_run(&chosen),
            // «Переключить файл»: строка списка — путь (с пометкой `● ` у текущего).
            PickAction::ViewFile => {
                let chosen = chosen.strip_prefix("● ").unwrap_or(chosen.as_str());
                self.open_view_path(Path::new(chosen))
            }
            // «Другая кодировка»: строка списка — подпись декодера или `auto`.
            PickAction::ViewerEncoding => {
                let name = chosen.strip_prefix("● ").unwrap_or(chosen.as_str());
                let name = name.split(" — ").next().unwrap_or(name);
                self.viewer_set_encoding(name)
            }
            // Корзина (`FM-92`, `FM-95`): строка списка — исходный путь записи.
            // Возврат — вопрос, а не тихий перенос: занятое имя на месте даст отказ
            // `occupied`, и молчать об этом нельзя (`FS-SAFETY.md` §7).
            PickAction::TrashRestore => self.trash_restore_pick(&chosen),
        }
    }

    /// Состояние поиска строкой: `найдено N · просмотрено M · …`.
    pub fn search_summary(&self) -> String {
        self.search
            .report
            .as_ref()
            .map(SearchReport::summary)
            .unwrap_or_default()
    }

    /// `Alt+F7`: форма поиска. Маска помнится с прошлого раза — как в TC.
    pub fn search_open(&mut self) -> Outcome {
        let root = self.pane(self.active).location().display().to_string();
        let mask = self.search.mask.clone();
        // Режим — из состояния: четвёртое поле формы показывает то, что сработает (`FM-95`).
        let regex = self.search.regex;
        self.dialog_open(Dialog::search(&root, &mask, regex))
    }

    /// Режим шаблона при поиске по содержимому (`FM-67`): подстрока или регулярное выражение.
    ///
    /// Переключатель живёт в состоянии, а не в диалоге: следующим `Alt+F7` человек ждёт тот же
    /// режим, что оставил. Строка ответа называет режим словом — `regex: on`/`off`, чтобы дверь
    /// отвечала так же, как `verify`.
    pub fn search_regex(&mut self, arg: &str) -> Outcome {
        let on = match arg.trim() {
            "" | "toggle" => !self.search.regex,
            "on" | "да" => true,
            "off" | "нет" => false,
            other => return Outcome::Error(format!("regex-unknown: {other}")),
        };
        self.search.regex = on;
        // Новый режим — новый взгляд на шаблон: старый отчёт о поиске к нему уже не относится.
        // Оставляем его как есть (человек мог не дочитать), но `state` покажет и режим.
        Outcome::Done
    }

    /// Текущий режим строкой — для двери `search regex` без аргумента.
    pub fn search_regex_text(&self) -> &'static str {
        if self.search.regex {
            "on"
        } else {
            "off"
        }
    }

    /// Поиск по содержимому сразу в режиме выражения — короткий путь без переключения режима.
    pub fn search_content_regex(&mut self, text: &str) -> Outcome {
        let mask = self.search.mask.clone();
        let subdirs = self.search.subdirs;
        self.search_start_with(&mask, text, subdirs, true)
    }

    /// Начать поиск: обход дерева уходит в очередь задач. Пустая маска означает «все файлы» (`*`):
    /// искать по содержимому, не зная имени, — обычное дело.
    pub fn search_start(&mut self, mask: &str, content: &str, subdirs: bool) -> Outcome {
        // Старая форма: подстрока. Режим выражения включается дверью `search regex on|off` —
        // или `search_start_with` из того, кто знает про режим (диалог с флажком, `FM-67`).
        self.search_start_with(mask, content, subdirs, self.search.regex)
    }

    /// Запуск поиска с явным режимом шаблона: подстрока или регулярное выражение (`FM-67`).
    pub fn search_start_with(
        &mut self,
        mask: &str,
        content: &str,
        subdirs: bool,
        regex: bool,
    ) -> Outcome {
        // Новый поиск заменяет прошлый список: висящий диалог закрывается, иначе
        // `wait` считал бы, что ответ уже пришёл, и отчёт не дошёл бы до `state`.
        self.dialog = None;
        self.pending_pick = None;
        let root = self.pane(self.active).location().to_path_buf();
        let mask = match mask.trim() {
            "" => "*".to_string(),
            other => other.to_string(),
        };
        let content = content.trim().to_string();
        let mut query = SearchQuery::new(root, &mask);
        if !subdirs {
            query = query.shallow();
        }
        if !content.is_empty() {
            query = if regex {
                query.with_regex(&content)
            } else {
                query.with_content(&content)
            };
        }
        let outcome = self.search_run(query);
        // `SearchQuery::with_regex` intentionally clears regex for empty content; still remember
        // the form's chosen mode so the next search opens with the same setting.
        self.search.regex = regex;
        outcome
    }

    /// Запуск готового запроса: окно поиска и сохранённый запрос идут **одним** путём —
    /// очередь, прогресс, отмена, `state.search` (`FM-65`). Второго механизма нет.
    pub fn search_run(&mut self, query: SearchQuery) -> Outcome {
        self.dialog = None;
        self.pending_pick = None;
        let state = SearchState {
            root: query.root.clone(),
            mask: query.mask.clone(),
            content: query.content.clone().unwrap_or_default(),
            // Режим — из запроса, а не из прошлого состояния: сохранённый запрос мог быть
            // сохранён подстрокой, и `search run` не должен тихо сделать его выражением.
            regex: query.regex,
            subdirs: query.subdirs,
            job: None,
            report: None,
            note: None,
        };
        let id = self.jobs.enqueue_search(query);
        self.search = SearchState {
            job: Some(id),
            ..state
        };
        self.last_job = None;
        Outcome::Done
    }

    /// `Esc` во время поиска: остановить обход, панель не трогать.
    pub fn search_cancel(&mut self) -> Outcome {
        match self.search.job.take() {
            Some(id) => self.cancel_job(id),
            None => Outcome::Error("search-idle".to_string()),
        }
    }

    /// Закрыть список попаданий (`Esc` в списке). Сам поиск уже закончен.
    pub fn search_close(&mut self) -> Outcome {
        let results_open = self.pending_pick == Some(PickAction::SearchHit)
            && self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == tn_core::dialog::DialogKind::Pick);
        if results_open {
            self.pending_pick = None;
            self.dialog = None;
            Outcome::Done
        } else {
            Outcome::Error("no-search-results".to_string())
        }
    }

    /// Состояние поиска — для протокола и `state`.
    pub fn search_state(&self) -> &SearchState {
        &self.search
    }

    /// Список попаданий: строки отчёта и путь за каждой строкой.
    pub(crate) fn search_items(&self) -> Vec<(String, PathBuf)> {
        match &self.search.report {
            Some(report) => report
                .hits
                .iter()
                .map(|hit| (hit.line_text(), hit.path.clone()))
                .collect(),
            None => Vec::new(),
        }
    }

    /// Подписи для списка в избранном (первая строка всегда «добавить»).
    pub fn favorites_items(&self) -> Vec<String> {
        let mut items = vec!["＋ добавить текущий каталог".to_string()];
        items.extend(self.favorites.iter().map(|path| path.display().to_string()));
        items
    }

    /// Корни, по которым ходят «следующий/предыдущий диск»: точки монтирования.
    pub fn drives() -> Vec<PathBuf> {
        // Список и правило «какой диск у пути» живут в `tn-fs`: одни и те же
        // для меню, колеса дисков и подписи в протоколе.
        tn_fs::drives()
    }

    /// Перейти на следующий (`forward`) или предыдущий диск.
    pub fn switch_drive(&mut self, forward: bool) -> Outcome {
        let drives = Self::drives();
        let current = self.pane(self.active).location().to_path_buf();
        // Текущий диск — самый длинный корень, который является предком пути.
        let index = tn_fs::root_of(&current, &drives);
        let target = match index {
            Some(index) => {
                let count = drives.len();
                let next = if forward {
                    (index + 1) % count
                } else {
                    (index + count - 1) % count
                };
                drives[next].clone()
            }
            None => drives[0].clone(),
        };
        if target == current {
            return Outcome::Error("no-other-drive".to_string());
        }
        self.navigate(self.active, &target)
    }

    /// Пресет быстрого фильтра: пустая строка — снять фильтр.
    pub fn filter_preset(&mut self, mask: &str) -> Outcome {
        let side = self.active;
        self.pane_mut(side).set_filter(mask.to_string());
        Outcome::Done
    }

    /// «Подсчитать размеры всех подкаталогов»: каждая папка — задача в очереди.
    pub fn enqueue_all_sizes(&mut self) -> Outcome {
        let side = self.active;
        let dirs: Vec<PathBuf> = self
            .pane(side)
            .rows()
            .iter()
            .filter(|entry| entry.is_dir() && !entry.is_parent())
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if dirs.is_empty() {
            return Outcome::Error("no-directories".to_string());
        }
        let mut first = None;
        for dir in dirs {
            let id = self.jobs.enqueue_measure(dir);
            first.get_or_insert(id);
        }
        match first {
            Some(id) => Outcome::Queued(id),
            None => Outcome::Error("no-directories".to_string()),
        }
    }

    /// Ветка по выделенному: показываются файлы отмеченных каталогов. Строки кладутся прямо в панель
    /// (`set_entries`), поэтому фоновый скан не нужен: каталогов обычно единицы, и это действие
    /// человека, а не обход диска.
    pub fn set_branch_selected(&mut self, side: Side, on: bool) -> Outcome {
        if !on {
            self.branch_jobs[side.index()] = None;
            self.branch[side.index()] = false;
            self.branch_failed[side.index()].clear();
            let path = self.pane(side).location().to_path_buf();
            self.request_scan(side, &path, false, true);
            return Outcome::Done;
        }
        let roots: Vec<PathBuf> = self
            .pane(side)
            .marked()
            .iter()
            .filter(|entry| entry.is_dir())
            .map(|entry| entry.path().to_path_buf())
            .collect();
        if roots.is_empty() {
            self.branch_jobs[side.index()] = None;
            self.branch_selected = false;
            return Outcome::Error("nothing-marked".to_string());
        }
        self.branch_selected = true;
        self.branch[side.index()] = false;
        self.branch_failed[side.index()].clear();
        let tab_index = self.tabs(side).active_index();
        let location = self.pane(side).location().to_path_buf();
        let id = self.jobs.enqueue_report(
            "branch-selected",
            roots.clone(),
            crate::jobs::ReportWork::BranchSelected {
                side,
                tab_index,
                location,
                roots,
            },
        );
        self.branch_jobs[side.index()] = Some(id);
        Outcome::Queued(id)
    }

    // ---- Сравнение каталогов, выделение в файл, командная строка ----------

    /// «Сравнить каталоги»: отчёт по двум панелям. Итог — то же окно отчёта, что у сумм: расхождение
    /// по байту, «только слева», «только справа», разный тип. Рекурсия и скрытие одинаковых —
    /// отдельные пункты меню, как в TC.
    pub fn compare_directories(&mut self, recursive: bool, hide_same: bool) -> Outcome {
        let left = self.pane(Side::Left).location().to_path_buf();
        let right = self.pane(Side::Right).location().to_path_buf();
        if left == right {
            return Outcome::Error("same-directory".to_string());
        }
        // Обход двух деревьев (с подкаталогами — сотни тысяч `stat`) — работа потока задач,
        // не окна (аудит 011, A4). Отчёт собирается там же и открывается по завершении.
        let id = self.jobs.enqueue_report(
            "compare-dirs",
            vec![left.clone(), right.clone()],
            jobs::ReportWork::CompareDirs {
                left,
                right,
                recursive,
                hide_same,
            },
        );
        Outcome::Queued(id)
    }
}
