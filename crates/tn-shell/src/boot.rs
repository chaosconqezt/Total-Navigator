//! Создание оболочки, каталоги панелей и порции скана. — методы `Shell` по темам:
//! правила видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    pub fn new_at(left: &Path, right: &Path) -> Result<Self, FsError> {
        Self::with_scans(left, right, ScanPool::production()?)
    }

    /// То же, но с явным путём настроек: так тест не трогает настоящий конфиг.
    pub fn new_at_with_keys(
        left: &Path,
        right: &Path,
        keys_path: PathBuf,
    ) -> Result<Self, FsError> {
        let mut shell = Self::with_scans(left, right, ScanPool::production()?)?;
        shell.keys_path = keys_path.clone();
        shell.theme_path = keys_path
            .parent()
            .map(|parent| parent.join("theme.conf"))
            .unwrap_or_else(|| PathBuf::from("theme.conf"));
        shell.load_keys();
        shell.load_theme();
        Ok(shell)
    }

    /// Та же оболочка, но с подставленным чтением каталогов: тест так проверяет
    /// поколения, не полагаясь на скорость диска.
    pub(crate) fn with_scans(left: &Path, right: &Path, scans: ScanPool) -> Result<Self, FsError> {
        // Журнал операций — в каталоге настроек (вилка A). В юнит-тестах он молчит: прогон
        // не имеет права писать в настоящий конфиг человека, а свой путь тест ставит сам.
        let journal = if cfg!(test) {
            journal::Journal::muted()
        } else {
            let journal = journal::Journal::open()?;
            journal.trim();
            journal
        };
        // В юнит-тестах корзина своя: F8 в тесте не имеет права трогать настоящую корзину
        // человека (журнал по той же причине молчит — см. выше).
        let trash_root = cfg!(test).then(|| {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::env::temp_dir().join(format!("tn-test-trash-{}-{id}", std::process::id()))
        });
        // В unit-тестах конфиг изолирован и не зависит от HOME/XDG: каждый Shell получает свой
        // путь. Интеграционные тесты задают TN_CONFIG_DIR дочернему процессу и отдельно проверяют
        // production resolver.
        let test_config_root = if cfg!(test) {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tn-test-config-{}-{id}", std::process::id()));
            Some(if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .map_err(|error| FsError::from_io(&error, Path::new(".")))?
                    .join(path)
            })
        } else {
            None
        };
        let queries_path = match &test_config_root {
            Some(root) => root.join("queries.json"),
            None => tn_fs::search::queries_path()?,
        };
        let keys_path = match &test_config_root {
            Some(root) => root.join("keys.conf"),
            None => tn_fs::config::keys_path()?,
        };
        let theme_path = match &test_config_root {
            Some(root) => root.join("theme.conf"),
            None => tn_fs::config::theme_path()?,
        };
        let mut shell = Self {
            branch: [false; 2],
            branch_jobs: [None, None],
            branch_failed: [Vec::new(), Vec::new()],
            scan_failed: [None, None],
            saved_selection: Vec::new(),
            journal,
            trash_root,
            journal_warning: None,
            journal_of_job: HashMap::new(),
            recovery_pending_parts: Vec::new(),
            recovery_pending_dismiss: None,
            verify: tn_fs::ops::VerifyMode::Off,
            dupes: None,
            dupe_cache: tn_fs::dupes::HashCache::new(),
            last_checksums: None,
            layout: LayoutState::default(),
            sync_dirs: false,
            watching: false,
            watch_stamps: [None, None],
            favorites: Vec::new(),
            pending_pick: None,
            search: SearchState::default(),
            search_panel: [None, None],
            saved_queries: Vec::new(),
            queries_path,
            queries_note: None,
            query_edit: None,
            pending_query_save: None,
            exclude_list: false,
            branch_selected: false,
            command_line: String::new(),
            command_history: Vec::new(),
            command_history_index: None,
            command_output: None,
            left: TabbedPane::new(left),
            right: TabbedPane::new(right),
            active: Side::Left,
            map: KeyMap::default_map(),
            stats: Stats::default(),
            quit: false,
            last_op: None,
            clipboard: None,
            clipboard_confirmed: None,
            system_clipboard: Box::new(NullClipboard),
            last_clipboard: None,
            properties_targets: Vec::new(),
            properties_snapshots: Vec::new(),
            terminal_program: None,
            quick: QuickState::default(),
            free_cache: HashMap::new(),
            free_asked: HashMap::new(),
            free_probe: None,
            thumbs: ThumbCache::new(thumbs::CACHE_CAPACITY),
            thumbs_pending: std::collections::HashSet::new(),
            thumbs_failed: HashMap::new(),
            menu: None,
            palette: None,
            dialogs: Vec::new(),
            next_dialog_id: 0,
            keys: None,
            pending_op: None,
            pending_rest: None,
            held_results: std::collections::VecDeque::new(),
            jobs: Jobs::production()?,
            scans,
            scan_epoch: [0, 0],
            scan_cancel: std::array::from_fn(|_| tn_fs::CancelToken::new()),
            pending_scans: Vec::new(),
            staged_entries: [Vec::new(), Vec::new()],
            staged_cursor: [None, None],
            finished_scans: Vec::new(),
            keys_path,
            keys_note: None,
            theme_options: Vec::new(),
            theme_id: "system".to_string(),
            theme_path,
            theme_note: None,
            last_job: None,
            views: HashMap::new(),
            viewer: None,
            preview_cache: tn_core::preview::PreviewCache::new(),
            editor: None,
            mass_rename: None,
            rename_target: None,
            split_target: None,
            join_target: None,
            shortcut_target: None,
            pending_trash_restore: None,
            attributes_target: None,
            window_rows: RENDER_WINDOW,
            text_rows: [None, None],
            text_cols: [None, None],
            text_zoom: TEXT_ZOOM_DEFAULT,
            text_wrap: false,
            // Бумага — по теме ОС, режим чтения выключен по умолчанию.
            text_paper: tn_core::textwin::TextPaper::System,
            reading_mode: false,
            reading_wrap_was: None,
            text_specials: false,
            text_focus: None,
            dialog_owner_hint: DialogOwner::Main,
            text_granularity: tn_core::edit::Granularity::Char,
            viewer_follow: false,
            viewer_outline_column: false,
            viewer_encoding: None,
            view_history: Vec::new(),
            help_back: None,
            window_menu_open: [0, 0],
            window_menu_shown: [false, false],
            window_menu_item: [None, None],
            measured: HashMap::new(),
            measured_partial: std::collections::HashSet::new(),
            measuring: None,
            watch: None,
            probe: WatchProbe::spawn(),
            watch_in_flight: false,
            last_watch: Instant::now(),
            last_editor_watch: Instant::now(),
            editor_intent: None,
            pending_editor_open: None,
            next_editor_request_id: 0,
            editor_generation: 0,
            replace_regex_mode: false,
            dirsnapshot_last: None,
            dirsnapshot_diff: None,
            pending_delete: None,
            pending_transfer: None,
            pending_compare: None,
            pending_paste: None,
            last_viewer_watch: Instant::now(),
        };
        shell.load(Side::Left, left, false)?;
        shell.load(Side::Right, right, false)?;
        shell.load_keys();
        shell.load_theme();
        // Сохранённые запросы читаются на старте: битый файл не роняет запуск, а называется
        // причиной в `state.search.note`.
        shell.load_saved_queries();
        Ok(shell)
    }

    pub fn new(start: &Path) -> Result<Self, FsError> {
        Self::new_at(start, start)
    }

    /// Прочитать каталог и показать его на панели. Сам `read_dir` делает поток чтения (`scans`), а не
    /// поток интерфейса (I24); этот вызов только ждёт ответ: команде `cd` нужен итог — ошибка «нет
    /// такого каталога» обязана прозвучать здесь, а не когда-нибудь потом.
    pub(crate) fn load(&mut self, side: Side, path: &Path, record: bool) -> Result<(), FsError> {
        // Показ каталога — это ответ на вопрос «что в этой папке»: список поиска на панели
        // закрывается, иначе панель показывала бы попадания под видом нового каталога.
        let _ = self.search_panel_off(side, "панель вернулась к каталогу");
        let epoch = self.request_scan(side, path, record, true);
        let start = Instant::now();
        loop {
            self.apply_scans();
            if let Some(index) = self
                .finished_scans
                .iter()
                .position(|(answered, _)| *answered == epoch)
            {
                let (_, result) = self.finished_scans.remove(index);
                return result;
            }
            if start.elapsed() >= SCAN_TIMEOUT {
                return Err(FsError::Io {
                    path: Some(path.to_path_buf()),
                    message: "скан не ответил".to_string(),
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Попросить прочитать каталог под новым поколением панели. Ответ придёт
    /// в `apply_scans`; никто не обязан его ждать — обновление панелей после
    /// операции как раз этого не делает.
    /// Загрузить фоновую вкладку при первом выборе. Повторные переключения ничего не запускают.
    pub(crate) fn scan_active_tab_if_needed(&mut self, side: Side) {
        let index = side.index();
        self.scan_cancel[index].cancel();
        // Invalidate any answer tied to the tab just left, even when the newly active tab
        // already has entries and therefore needs no new disk scan.
        self.scan_epoch[index] = self.scan_epoch[index].wrapping_add(1);
        if !self.pane(side).needs_initial_scan() {
            return;
        }
        if self.search_panel[side.index()].is_some() {
            let _ = self.search_panel_off(side, "переключена вкладка");
        }
        let path = self.pane(side).location().to_path_buf();
        self.request_scan(side, &path, false, false);
    }

    pub(crate) fn request_scan(
        &mut self,
        side: Side,
        path: &Path,
        record: bool,
        waiter: bool,
    ) -> u64 {
        // Панель показывает список поиска: чтение каталога её не заменяет. Запрос не
        // отправляем вовсе — иначе ответ пришёл бы и затёр строки списка.
        if self.search_panel[side.index()].is_some() {
            return self.scan_epoch[side.index()];
        }
        let index = side.index();
        self.scan_cancel[index].cancel();
        self.scan_cancel[index] = tn_fs::CancelToken::new();
        let cancel = self.scan_cancel[index].clone();
        let epoch = self.scan_epoch[index].wrapping_add(1);
        self.scan_epoch[index] = epoch;
        // Новое чтение начинается с чистого листа: «список неполон» относилось к прошлому обходу.
        self.scan_failed[side.index()] = None;
        self.pending_scans.push(PendingScan {
            side,
            path: path.to_path_buf(),
            epoch,
            record,
            waiter,
            // Переезд виден по пути: панель уедет только когда ответ применится,
            // поэтому «тот же каталог» проверять нечего — проверять надо только
            // перечитывание, где панель уже стоит на месте.
            moving: self.pane(side).location() != path,
            applied: false,
            tree: false,
            cursor_before_scan: self.pane(side).cursor_path().map(Path::to_path_buf),
        });
        self.scans
            .request_mode_cancelable(path.to_path_buf(), epoch, self.branch[index], cancel);
        epoch
    }

    /// Запросить чтение раскрытых, но ещё не загруженных ветвей дерева.
    /// Ответы возвращаются тем же фоновым пулом, что и чтение списков панелей.
    pub(crate) fn request_tree_pending(&mut self, side: Side) {
        let epoch = self.scan_epoch[side.index()];
        let paths = self.pane(side).directory_tree().pending_expansions();
        for path in paths {
            if self
                .pending_scans
                .iter()
                .any(|pending| pending.tree && pending.side == side && pending.path == path)
            {
                continue;
            }
            self.pending_scans.push(PendingScan {
                side,
                path: path.clone(),
                epoch,
                record: false,
                waiter: false,
                moving: false,
                applied: false,
                tree: true,
                cursor_before_scan: None,
            });
            self.scans.request_tree(path, epoch);
        }
    }

    /// Забрать готовые сканы. Ответ применяется, только если поколение то же, под которым его просили,
    /// и (для перечитывания) панель всё ещё в том же каталоге (I3). Партии одного чтения применяются
    /// по мере прихода: первая сразу делает панель живой, следующие дополняют список, а не заменяют.
    pub fn apply_scans(&mut self) {
        while let Some(answer) = self.scans.poll_one() {
            self.apply_answer(answer, true);
        }
        self.flush_staged();
    }

    /// Показать панели накопленные партии: одна пересборка списка на все.
    pub(crate) fn flush_staged(&mut self) {
        for side in [Side::Left, Side::Right] {
            let entries = std::mem::take(&mut self.staged_entries[side.index()]);
            if entries.is_empty() {
                continue;
            }
            self.pane_mut(side).append_entries(entries);
            // Курсор возвращается на тот же файл, а не на ту же строку (I22).
            if let Some(path) = self.staged_cursor[side.index()].take()
                && self.pane(side).cursor() == 0
            {
                self.pane_mut(side).set_cursor_to_path(&path);
            }
        }
    }

    /// Применить один ответ чтения.
    /// Отдельная функция, чтобы «партия или конец», «первая ли это партия» и «кто ждёт» проверялись
    /// тестом без диска и без гонок. `defer` — копить партии до конца кадра вместо пересборки на
    /// каждую; ответ, применённый сам по себе, виден панели сразу.
    pub(crate) fn apply_answer(&mut self, answer: scans::Answer, defer: bool) {
        let Some(index) = self.pending_scans.iter().position(|pending| {
            pending.epoch == answer.epoch
                && pending.path == answer.path
                && pending.tree == answer.tree
        }) else {
            // Запрос из прошлой жизни: ответ никому не нужен.
            return;
        };
        let side = self.pending_scans[index].side;
        let epoch = self.pending_scans[index].epoch;
        let record = self.pending_scans[index].record;
        let waiter = self.pending_scans[index].waiter;
        let moving = self.pending_scans[index].moving;
        let applied = self.pending_scans[index].applied;
        let current = self.scan_epoch[side.index()];
        if answer.tree {
            // Скан дерева обновляет только кэш дочерних каталогов; он не меняет
            // список файлов, курсор панели или её текущий каталог.
            let applied_children = match answer.result {
                Ok(batch) => batch.directories.is_some_and(|children| {
                    self.pane_mut(side)
                        .directory_tree_mut()
                        .set_children(&answer.path, children)
                }),
                Err(_) => false,
            };
            self.pending_scans.remove(index);
            if applied_children && self.pane(side).tree_mode() {
                self.request_tree_pending(side);
            }
            return;
        }
        // Ответ на чтение, заказанное до списка поиска: панель показывает попадания,
        // и каталог поверх них был бы подменой. Запись снимается, ожидающий получает «готово».
        if self.search_panel[side.index()].is_some() {
            self.stats.stale += 1;
            if waiter && !applied {
                self.finished_scans.push((epoch, Ok(())));
            }
            self.pending_scans.remove(index);
            return;
        }
        // Переход применяет новый путь сам, поэтому «тот же каталог» требуется
        // только от перечитывания: там панель уже стоит на месте.
        let same_place = self.pane(side).location() == answer.path;
        let fresh = scans::accepts(epoch, current) && (moving || same_place);
        if !fresh {
            self.stats.stale += 1;
        }

        match answer.result {
            Err(FsError::Canceled) if !fresh => {
                if waiter && !applied {
                    self.finished_scans.push((epoch, Err(FsError::Canceled)));
                }
                self.pending_scans.remove(index);
                return;
            }
            Ok(batch) => {
                // Ожидающий получает ответ на первой же партии: ошибку «нет
                // такого каталога» уже нельзя получить, а ждать конца каталога
                // в 50 тыс. файлов незачем — панель уже можно показывать.
                if waiter && !applied {
                    self.finished_scans.push((epoch, Ok(())));
                    self.pending_scans[index].applied = true;
                }
                if fresh {
                    self.stats.entries_seen += batch.entries.len() as u64;
                    self.stats.batches += 1;
                    // «Не прочитано» — свойство показанного списка: полное чтение
                    // стирает прошлые жалобы, ветка приносит свои.
                    self.branch_failed[side.index()] = batch.failed.clone();
                    let spec = self.views.get(&answer.path).copied().unwrap_or_default();
                    let pane = self.pane_mut(side);
                    if !applied {
                        if record {
                            pane.navigate_to(answer.path.clone());
                        } else if moving {
                            pane.reset_location(answer.path.clone());
                        }
                        pane.set_sort(spec);
                        pane.set_entries_partial(batch.entries);
                        self.pending_scans[index].applied = true;
                    } else if defer {
                        // Не пересобираем список на каждую партию: копим до конца
                        // кадра (`flush_staged`), иначе 500 партий по 200 имён
                        // дают 500 полных пересборок — секунды на пустом месте.
                        self.staged_entries[side.index()].extend(batch.entries);
                        if !moving && self.staged_cursor[side.index()].is_none() {
                            self.staged_cursor[side.index()] =
                                self.pending_scans[index].cursor_before_scan.clone();
                        }
                    } else {
                        pane.append_entries(batch.entries);
                        if !moving {
                            let previous = self.pending_scans[index].cursor_before_scan.clone();
                            if let Some(path) = previous
                                && self.pane(side).cursor() == 0
                            {
                                self.pane_mut(side).set_cursor_to_path(&path);
                            }
                        }
                    }
                    if batch.last {
                        // Конец чтения — показываем всё накопленное сразу: список
                        // обязан быть полным к тому моменту, как пропадёт «читаю».
                        self.flush_staged();
                        self.pane_mut(side).prune_missing_marks();
                        self.pane_mut(side).finish_cursor_focus();
                    }
                }
                if batch.last {
                    if fresh {
                        self.stats.scans += 1;
                        // Чтение дошло до конца — прежняя жалоба больше не про этот список.
                        self.scan_failed[side.index()] = None;
                    }
                    self.pending_scans.remove(index);
                }
            }
            Err(error) => {
                if waiter && !applied {
                    // Ни одной партии ещё не было: ожидающий получает отказ, и молчать не о чем.
                    self.finished_scans.push((epoch, Err(error)));
                } else {
                    self.stats.errors += 1;
                    // Партии уже показаны, и ожидающий получил `Ok` — значит префикс каталога
                    // выглядит законченным списком. Причина теперь едет вместе со списком
                    // (`Ok` сразу, но с честным «неполон»).
                    if applied {
                        self.scan_failed[side.index()] = Some(error.to_string());
                    }
                    self.pane_mut(side).finish_cursor_focus();
                }
                self.pending_scans.remove(index);
            }
        }
    }

    /// Дождаться, пока все запрошенные сканы ответят. Так `screen`, `state` и
    /// `status` показывают то же, что показали бы при синхронном чтении, но
    /// файловые вызовы делает поток чтения.
    pub fn settle_scans(&mut self) {
        // Режим эскизов: пока панель ждёт каталог, заказываем миниатюры того,
        // что видно. Это очередь задач, а не работа в этом потоке (I24).
        self.sync_thumbs();
        self.sync_quick();
        let start = Instant::now();
        loop {
            self.apply_scans();
            if self.pending_scans.is_empty() {
                return;
            }
            if start.elapsed() >= SCAN_TIMEOUT {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Запомнить вид текущей папки перед уходом: сортировка, равная умолчанию, не хранится.
    pub(crate) fn remember_view(&mut self, side: Side) {
        let pane = self.pane(side);
        let path = pane.location().to_path_buf();
        let spec = pane.sort();
        if spec == SortSpec::default() {
            self.views.remove(&path);
        } else {
            self.views.insert(path, spec);
        }
    }

    pub fn pane(&self, side: Side) -> &Pane {
        self.tabs(side).active()
    }

    pub fn pane_mut(&mut self, side: Side) -> &mut Pane {
        self.tabs_mut(side).active_mut()
    }

    /// Сколько вкладок у панели: это видят и человек, и протокол.
    pub fn tabs_count(&self, side: Side) -> usize {
        self.tabs(side).tabs.len()
    }

    pub fn tabs(&self, side: Side) -> &TabbedPane {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn tabs_mut(&mut self, side: Side) -> &mut TabbedPane {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub fn active(&self) -> Side {
        self.active
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub fn has_quit(&self) -> bool {
        self.quit
    }

    /// Забрать запрос выхода один раз: окно может отказать и показать причину, не закрываясь позже.
    pub fn take_quit(&mut self) -> bool {
        std::mem::take(&mut self.quit)
    }

    pub fn navigate(&mut self, side: Side, path: &Path) -> Outcome {
        // Полная блокировка вкладки: панель не двигается с места.
        if self.tabs(side).active_lock() == 1 {
            return Outcome::Error("locked-tab".to_string());
        }
        self.remember_view(side);
        match self.load(side, path, true) {
            Ok(()) => {
                self.stats.navigations += 1;
                if self.pane(side).tree_mode() {
                    self.request_tree_pending(side);
                }
                // «Синхронная смена каталогов»: вторая панель идёт следом.
                // Себя же не трогаем — иначе бесконечный обмен.
                if self.sync_dirs {
                    let other = side.other();
                    if self.pane(other).location() != path {
                        let target = path.to_path_buf();
                        let _ = self.load(other, &target, false);
                    }
                }
                Outcome::Done
            }
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(error.wire())
            }
        }
    }

    /// Выход на уровень выше (`Backspace` / `Enter` на `..`): курсор остаётся на
    /// каталоге, из которого вышли, а не прыгает на первую строку `..`.
    pub(crate) fn leave_dir(&mut self, side: Side) -> Outcome {
        let leaving = self.pane(side).location().to_path_buf();
        let Some(parent) = parent_of(&leaving) else {
            return Outcome::Done;
        };
        let outcome = self.navigate(side, &parent);
        if matches!(outcome, Outcome::Done) {
            self.pane_mut(side).set_cursor_to_path(&leaving);
        }
        outcome
    }

    /// Нажатие клавиши по строке привязки: `f5`, `ctrl-f3`, `num+`. Открытые меню и палитра забирают
    /// клавиши первыми (I20): стрелка в открытом меню двигает пункт, а не курсор в панели.
    pub fn press(&mut self, text: &str) -> Outcome {
        if let Some(outcome) = self.press_over_windows(text, false) {
            return outcome;
        }
        // Редактор — самый верхний слой: он забирает и буквы, и `Esc`,
        // иначе набор уходил бы в панель под ним (I20). Раскрытое меню окна — над ним.
        if self.editor.is_some()
            && let Some(outcome) = self
                .press_in_window_menu_of(tn_core::winmenu::WindowKind::Editor, text)
                .or_else(|| self.editor_press(text))
        {
            return outcome;
        }
        // Просмотр — следующий слой после диалогов и меню: `Esc` закрывает его,
        // а не снимает фильтр панели под ним (I20, порядок `Esc`). Раскрытое меню — над ним.
        if self.viewer.is_some()
            && let Some(outcome) = self
                .press_in_window_menu_of(tn_core::winmenu::WindowKind::Viewer, text)
                .or_else(|| self.press_in_viewer(text))
        {
            return outcome;
        }
        self.press_global(text)
    }
}
