//! Очередь задач, слежение, отмена, журнал отмены.

use super::*;

impl Shell {
    pub(crate) fn apply_selection_done(&mut self, selection: jobs::SelectionDone) -> Outcome {
        let active_tab = match selection.side {
            crate::Side::Left => self.left.active_index(),
            crate::Side::Right => self.right.active_index(),
        };
        let current_epoch = self.scan_epoch[selection.side.index()];
        let fresh = self.active == selection.side
            && active_tab == selection.tab_index
            && current_epoch == selection.epoch
            && self.pane(selection.side).location() == selection.location;
        if !fresh {
            self.stats.stale += 1;
            return Outcome::Done;
        }
        if selection.paths.is_empty() {
            return Outcome::Error("selection-empty".to_string());
        }
        let count = self
            .pane_mut(selection.side)
            .restore_marks(&selection.paths);
        if count == 0 {
            Outcome::Error("nothing-restored".to_string())
        } else {
            Outcome::Done
        }
    }

    pub(crate) fn transfer(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
    ) -> Outcome {
        self.transfer_with_verify(kind, sources, destination, policy, moving, self.verify)
    }

    /// Та же передача, но с явным режимом проверки копии: диалог передачи задаёт
    /// его только для этой передачи, сессионный режим не трогается (I.7/A3).
    pub(crate) fn transfer_with_verify(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
        verify: tn_fs::ops::VerifyMode,
    ) -> Outcome {
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        // Источники запоминаются **здесь**, в момент выбора: пока задача ждёт очереди или висит на
        // конфликте, по тому же пути может оказаться другой файл — и перенос унёс бы его
        // (`FS-SAFETY.md` §3, аудит к.
        let confirmed = match crate::tools::confirm_all(sources) {
            Ok(confirmed) => confirmed,
            Err(error) => {
                self.stats.errors += 1;
                return Outcome::Error(error.wire());
            }
        };
        self.run_transfer_confirmed(
            kind,
            moving,
            confirmed,
            destination.to_path_buf(),
            policy,
            false,
            None,
            verify,
        )
    }

    /// Единая постановка подтверждённой передачи: журнал до запуска, оба снимка — в задачу.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_transfer_confirmed(
        &mut self,
        kind: &'static str,
        moving: bool,
        confirmed: Vec<tn_fs::Confirmed>,
        destination: PathBuf,
        policy: ConflictPolicy,
        ignore_space: bool,
        seen: Option<tn_fs::ops::Snapshot>,
        verify: tn_fs::ops::VerifyMode,
    ) -> Outcome {
        let sources: Vec<PathBuf> = confirmed.iter().map(|given| given.path.clone()).collect();
        let entry = self.journal_intent(kind, &sources, Some(&destination), false);
        let id = self.jobs.enqueue_transfer_confirmed_seen(
            kind,
            moving,
            confirmed,
            destination,
            policy,
            ignore_space,
            seen,
            verify,
        );
        self.link_journal(id, entry);
        Outcome::Queued(id)
    }

    /// Передача ставится в очередь, а не выполняется здесь: поток интерфейса не ждёт
    /// диск (M6, I12). Итог придёт в `drain_jobs` — с `wait` его дождётся агент,
    /// а человек увидит прогресс в строке состояния.
    ///
    /// Источники идут в задачу **снимками** (`transfer`): очередь помнит элемент, а не имя.
    pub(crate) fn run_transfer_opts(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
        ignore_space: bool,
        verify: tn_fs::ops::VerifyMode,
    ) -> Outcome {
        self.run_transfer_seen(
            kind,
            sources,
            destination,
            policy,
            moving,
            ignore_space,
            None,
            verify,
        )
    }

    /// То же, но с ожиданием: `seen` — снимок назначения из диалога конфликта.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_transfer_seen(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
        ignore_space: bool,
        seen: Option<tn_fs::ops::Snapshot>,
        verify: tn_fs::ops::VerifyMode,
    ) -> Outcome {
        // Запись намерения предшествует запуску рабочего потока.
        let entry = self.journal_intent(kind, sources, Some(destination), false);
        let id = self.jobs.enqueue_transfer_seen(
            kind,
            moving,
            sources.to_vec(),
            destination.to_path_buf(),
            policy,
            ignore_space,
            seen,
            verify,
        );
        self.link_journal(id, entry);
        Outcome::Queued(id)
    }

    /// Удаление идёт в рабочем потоке: подтверждения и намерение в журнал снимаются до запуска,
    /// а `take_job_result` запишет итог и перечитает панели.
    pub(crate) fn run_delete_confirmed(
        &mut self,
        targets: Vec<tn_fs::Confirmed>,
        mode: DeleteMode,
    ) -> Outcome {
        if targets.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let sources: Vec<PathBuf> = targets.iter().map(|target| target.path.clone()).collect();
        let trash = mode == DeleteMode::Trash;
        let roots = if trash {
            match self.trash_roots() {
                Ok(roots) => Some(roots),
                Err(error) => return Outcome::Error(error.wire()),
            }
        } else {
            None
        };
        let entry = self.journal_intent("delete", &sources, None, trash);
        let id = self.jobs.enqueue_delete_in(targets, trash, roots);
        self.link_journal(id, entry);
        Outcome::Queued(id)
    }

    /// Подменить опрос свободного места целевого тома для очереди задач (тестам и сценариям).
    pub fn set_free_space_probe(&mut self, probe: jobs::FreeSpaceFn) {
        self.jobs.set_free_space_probe(probe);
    }

    /// Подтянуть очередь без команды: так `state` и `screen` видят свежий прогресс, а не тот, что
    /// был на прошлой команде. Разбирает всё до конца: протокол обязан быть повторяемым, а «половина
    /// ответов» зависела бы от скорости машины.
    pub fn tick(&mut self) {
        let _ = self.drain_jobs();
        self.apply_scans();
        // Отложенная проверка крупного файла: кадр делает её сам, а не набор.
        let pending = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.check_pending);
        if pending {
            self.refresh_editor_check();
        }
        self.poll_editor_watch();
        self.poll_viewer_watch();
        // Свободное место тома: ответ берётся готовым, вопрос — не чаще FREE_EVERY.
        self.poll_free_space();
    }

    /// Подтянуть очередь и чтение с бюджетом времени — для кадра окна.
    /// В отличие от `tick` разбирает столько ответов, сколько успевает за `budget`, и говорит,
    /// осталось ли что-то (`Tick::more`): остаток достанется следующему кадру. Здесь же смотрится
    /// отпечаток каталога активной панели — чужой файл появляется в списке без `F2`. В протоколе
    /// этого нет намеренно: иначе `screen` перестал бы быть повторяемым.
    pub fn tick_budgeted(&mut self, budget: Duration) -> Tick {
        let start = Instant::now();
        let mut tick = Tick::default();
        loop {
            let mut moved = false;
            if let Some(answer) = self.scans.poll_one() {
                self.apply_answer(answer, true);
                tick.batches += 1;
                moved = true;
            }
            if let Some(finished) = self.jobs.poll_one() {
                if let Some(outcome) = self.take_job_result(finished) {
                    self.last_job = Some(outcome);
                }
                tick.jobs += 1;
                moved = true;
            }
            if !moved || start.elapsed() >= budget {
                break;
            }
        }
        self.flush_staged();
        self.sync_thumbs();
        self.sync_quick();
        self.poll_watch();
        self.poll_editor_watch();
        self.poll_viewer_watch();
        // Свободное место тома: готовый ответ — сразу, вопрос — не чаще FREE_EVERY.
        // Своего «ещё не всё» у него нет: кадр не обязан ждать `df`.
        self.poll_free_space();
        // Отложенная автопроверка: крупный файл проверяется раз в кадр, а не на
        // каждую букву — и кадр знает, что работа ещё есть.
        let pending_check = self
            .editor
            .as_ref()
            .filter(|editor| editor.check_pending)
            .is_some_and(|editor| editor.last_check.elapsed() >= CHECK_EVERY);
        if pending_check {
            self.refresh_editor_check();
            tick.more = true;
        }
        tick.more = tick.more || self.has_pending_work();
        tick
    }

    /// Есть ли работа, ради которой стоит просить следующий кадр.
    pub fn has_pending_work(&self) -> bool {
        self.jobs.open() > 0 || self.has_pending_scans()
    }

    /// Сравнить отпечаток каталога активной панели с прошлым — не чаще раза в `WATCH_EVERY`.
    /// Изменился — перечитать панель тем же путём, что `F2`. Отпечаток снимает зонд в своём потоке
    /// (`tn_fs::WatchProbe`): самого `stat` здесь нет — кадр кладёт просьбу и забирает ответ, так
    /// каталог на сетевом диске не подвешивает окно на каждом кадре (B8, I24).
    pub fn poll_watch(&mut self) -> bool {
        // Хвост растущего файла важнее отпечатка каталога: пока окно просмотра
        // открыто с `follow`, кадр дочитывает файл.
        if self.viewer_follow_tick() {
            return true;
        }
        let current = self.pane(self.active).location().to_path_buf();
        let mut changed = false;
        if let Some(stamp) = self.probe.poll() {
            self.watch_in_flight = false;
            // Ответ про каталог, из которого панель уже уехала, бесполезен:
            // сравнивать его с новым адресом значило бы перечитать панель зря.
            if stamp.path() == current.as_path() {
                changed = match &self.watch {
                    Some(previous) => previous.differs(&stamp),
                    None => false,
                };
                self.watch = Some(stamp);
            }
        }
        if changed {
            let side = self.active;
            // Пока предыдущее чтение не применилось, второй запрос только добавил
            // бы поколение и отбросил уже пришедшие партии.
            if !self
                .pending_scans
                .iter()
                .any(|pending| pending.side == side)
            {
                self.request_scan(side, &current, false, false);
                return true;
            }
        }
        // Просим новый снимок: не чаще `WATCH_EVERY` и не поверх прошлой просьбы.
        if !self.watch_in_flight && self.last_watch.elapsed() >= WATCH_EVERY {
            self.last_watch = Instant::now();
            self.watch_in_flight = self.probe.ask(&current);
        }
        changed
    }

    /// То же без оглядки на интервал: так тест проверяет реакцию, не полагаясь
    /// на часы.
    pub fn watch_now(&mut self) -> bool {
        self.last_watch = Instant::now();
        let side = self.active;
        let path = self.pane(side).location().to_path_buf();
        // Пока предыдущее чтение этой панели не применилось, второй запрос только
        // добавил бы поколение и отбросил уже пришедшие партии.
        if self
            .pending_scans
            .iter()
            .any(|pending| pending.side == side)
        {
            return false;
        }
        let changed = match &self.watch {
            Some(stamp) if stamp.path() == path.as_path() => stamp.changed(),
            // Панель уехала в другой каталог: сравнивать нечего, отпечаток новый.
            _ => false,
        };
        self.watch = Some(DirStamp::take(&path));
        if !changed {
            return false;
        }
        self.request_scan(side, &path, false, false);
        true
    }

    /// Забрать готовые задачи. Конфликт не ошибка: он открывает диалог и запоминает остаток работы,
    /// чтобы ответ продолжил операцию с того же места. Вызывается из `dispatch` и из отрисовки:
    /// у очереди нет своего цикла событий, её двигает тот, кто пришёл за состоянием.
    pub fn drain_jobs(&mut self) -> Option<Outcome> {
        let mut last = None;
        while let Some(finished) = self.jobs.poll_one() {
            if let Some(outcome) = self.take_job_result(finished) {
                last = Some(outcome);
            }
        }
        if let Some(outcome) = &last {
            self.last_job = Some(outcome.clone());
        }
        last
    }

    /// Разобрать один итог задачи. Отдельной функцией, потому что у итога два потребителя: команда
    /// (`drain_jobs` — разбирает всё до конца) и кадр окна (`tick_budgeted` — сколько успевает за
    /// бюджет). Правила применения у них обязаны быть одни, иначе `wait` и окно покажут разное.
    pub(crate) fn take_job_result(&mut self, mut finished: jobs::Finished) -> Option<Outcome> {
        // Окончательный итог закрывает намерение; ожидание вопроса его не закрывает: при
        // перезапуске исход оставшейся работы неизвестен.
        let state = if finished.low_space.is_some() {
            "pending"
        } else if let Some(report) = &finished.report {
            match report {
                Ok(done) => match &done.report {
                    Some(report) => crate::props::state_word(report.state()),
                    None => "failed", // у журналируемой операции обязан быть итог движка
                },
                Err(FsError::Canceled) => "canceled",
                Err(_) => "failed",
            }
        } else {
            crate::props::journal_result_state(&finished.result)
        };
        self.close_journal_of_job(finished.id, state);
        // Прежде чем разбирать итог — решается судьба остатка, который ждал именно его.
        self.continue_after_first_step(&mut finished);
        if let Some((request_id, path)) = finished.editor_request.clone() {
            let pending = self.pending_editor_open.clone();
            let Some(pending) = pending.filter(|pending| {
                pending.job_id == finished.id
                    && pending.request_id == request_id
                    && pending.path == path
            }) else {
                return Some(Outcome::Done);
            };
            let current_editor = self
                .editor
                .as_ref()
                .map(|editor| (editor.path().to_path_buf(), editor.buffer().revision()));
            if current_editor != pending.previous_editor
                || self.editor_generation != pending.editor_generation
            {
                self.pending_editor_open = None;
                return Some(Outcome::Done);
            }
            self.pending_editor_open = None;
            return Some(match finished.editor_open.take() {
                Some(Ok(done)) if done.request_id == request_id && done.path == path => {
                    self.apply_editor_read(done)
                }
                Some(Err(error)) => {
                    self.stats.errors += 1;
                    Outcome::Error(error.wire())
                }
                Some(Ok(_)) => Outcome::Error("editor-open-stale-result".to_string()),
                None => match finished.result {
                    Err(error) => {
                        self.stats.errors += 1;
                        Outcome::Error(error.wire())
                    }
                    Ok(_) => Outcome::Error("editor-open-result-missing".to_string()),
                },
            });
        }
        if finished.kind == "compare-transfer" {
            // Итог сравнения нужен только если задача всё ещё та самая,
            // которую ждали; устаревший или потерявший намерение итог молча уходит.
            let pending = self.pending_compare.take();
            let Some(pc) = pending.filter(|pc| pc.job_id == finished.id) else {
                return Some(Outcome::Done);
            };
            if self.modal_dialog_open() {
                return Some(Outcome::Done);
            }
            return Some(match finished.compare {
                Some(done) => {
                    let mut pc = pc;
                    pc.report = Some(done.report);
                    self.open_compare_dialog(pc)
                }
                None => match finished.result {
                    Ok(_) => Outcome::Done,
                    // Отмена сравнения возвращает в диалог передачи: источники
                    // и строки там не теряются.
                    Err(FsError::Canceled) => self.reopen_transfer_dialog(&pc),
                    Err(error) => {
                        self.stats.errors += 1;
                        Outcome::Error(error.wire())
                    }
                },
            });
        }
        if finished.kind == "branch-selected" {
            let side = [Side::Left, Side::Right]
                .into_iter()
                .find(|side| self.branch_jobs[side.index()] == Some(finished.id));
            if let Some(side) = side {
                let index = side.index();
                self.branch_jobs[index] = None;
                match finished.report.as_ref() {
                    Some(Ok(done)) => {
                        let Some(branch) = done.branch.as_ref() else {
                            return Some(Outcome::Done);
                        };
                        if self.tabs(side).active_index() != branch.tab_index
                            || self.pane(side).location() != branch.location
                        {
                            if self.active == side {
                                self.branch_selected = false;
                            }
                            return Some(Outcome::Done);
                        }
                        if branch.entries.is_empty() {
                            if self.active == side {
                                self.branch_selected = false;
                            }
                            return Some(Outcome::Error("branch-empty".to_string()));
                        }
                        self.pane_mut(side).set_entries(branch.entries.clone());
                        self.branch[index] = true;
                        self.branch_failed[index] = branch.failed.clone();
                        Some(Outcome::Done)
                    }
                    Some(Err(error)) => {
                        if self.active == side {
                            self.branch_selected = false;
                        }
                        Some(Outcome::Error(error.wire()))
                    }
                    None => Some(Outcome::Done),
                }
            } else {
                Some(Outcome::Done)
            }
        } else {
            // Один вопрос за раз: если этот итог хочет диалог, а диалог уже открыт, итог ждёт своей
            // очереди. Иначе второй вопрос заменял первый вместе с его `pending_op` — человек терял
            // вопрос, на который собирался ответить.
            // Обычный поиск тоже открывает отчёт или список; только обновление уже открытой панели
            // результатов применяется без диалога и не должно ждать ответа на другой вопрос.
            let search_dialog = finished.search.is_some()
                && !self
                    .search_panel
                    .iter()
                    .flatten()
                    .any(|panel| panel.job == Some(finished.id));
            if self.modal_dialog_open() && (search_dialog || result_wants_a_dialog(&finished)) {
                self.held_results.push_back(finished);
                return None;
            }
            {
                // Быстрый просмотр: содержимое того файла, что заказали. Если курсор
                // уже ушёл дальше — ответ устарел, и показывать его нельзя.
                if let Some(view) = finished.quick.clone() {
                    if self.quick.on
                        && self.quick.requested.as_deref()
                            == finished.sources.first().map(PathBuf::as_path)
                    {
                        match view {
                            Ok(view) => {
                                self.quick.view = Some(view);
                                self.quick.error = None;
                            }
                            Err(error) => {
                                self.quick.view = None;
                                self.quick.error = Some(error.code().to_string());
                            }
                        }
                    }
                    return Some(Outcome::Done);
                }
                // Эскизы: данные не менялись, отчёт не нужен — только кэш и `state`.
                // Отказ по одному файлу не валит пачку: он ложится в `thumbs.failed`.
                if !finished.thumbs.is_empty() {
                    for (path, size, modified, result) in finished.thumbs.clone() {
                        self.thumbs_pending.remove(&path);
                        match result {
                            Ok(thumb) => {
                                self.thumbs_failed.remove(&path);
                                self.thumbs.insert(path, Stamp::new(size, modified), thumb);
                            }
                            Err(error) => {
                                self.thumbs_failed.insert(path, error.code().to_string());
                            }
                        }
                    }
                    // Следующая пачка: окно могло прокрутиться, пока считали.
                    self.sync_thumbs();
                    return Some(Outcome::Done);
                }
                // Поиск: данные не менялись, поэтому ни журнала отмены, ни `last_op`.
                // Итог — список попаданий; `cancelled` и `truncated` видны в `state`.
                if let Some(report) = finished.search.clone() {
                    self.search.job = None;
                    // Пересчёт списка на панели: строки заменяются на свежие попадания,
                    // отдельный экран отчёта не открывается.
                    if self.apply_panel_search(finished.id, &report) {
                        self.search.report = Some(report);
                        return Some(Outcome::Done);
                    }
                    let items: Vec<String> =
                        report.hits.iter().map(|hit| hit.line_text()).collect();
                    let summary = report.summary();
                    self.search.report = Some(report);
                    if items.is_empty() {
                        let _ = self.dialog_open(Dialog::report("Поиск файлов", summary, None));
                        return Some(Outcome::Done);
                    }
                    self.pending_pick = Some(PickAction::SearchHit);
                    let dialog = Dialog::pick("Результаты поиска", items, Some(summary));
                    return Some(self.dialog_open(dialog));
                }
                // Счёт размера: ничего не менялось, поэтому нет ни журнала отмены,
                // ни `last_op` — только число, которое теперь видно в строке.
                if let Some(size) = finished.measure.clone() {
                    self.measured.insert(size.path.clone(), size.bytes);
                    if self.measuring.as_deref() == Some(size.path.as_path()) {
                        self.measuring = None;
                    }
                    // Счёт неполон: число в строке есть, но оно занижено, и
                    // `state.panel` отдаёт это вместе с ним — «размер посчитан» не обещается
                    // молча. Отдельного вопроса отмена не задаёт: человек сам её нажал.
                    if !size.complete {
                        self.measured_partial.insert(size.path.clone());
                    } else {
                        self.measured_partial.remove(&size.path);
                    }
                    return Some(Outcome::Done);
                }
                // Отмена — тоже задача очереди, но её отчёт говорит не о данных, а о
                // возврате: её журнал не касается, и в `last_op` ей не место.
                if let Some(digest) = finished.digest.clone() {
                    let lines = digest.lines();
                    self.last_checksums = Some(digest);
                    let title = format!("CRC-суммы: файлов {}", lines.len());
                    let _ = self.dialog_open(Dialog::report(&title, lines.join("\n"), None));
                    return Some(Outcome::Done);
                }
                // Одинаковые файлы: отчёт ничего не меняет на диске, поэтому ни журнала
                // операций, ни `last_op` — только группы, которые теперь видны в `state` и дверью.
                // Снимок каталога: отчёт сравнения окном, снятие — строкой.
                // Действий с файлами отсюда нет и быть не должно: экран только рассказывает.
                if let Some(done) = finished.dirsnapshot.clone() {
                    return Some(if let Some(diff) = done.diff.clone() {
                        let body = diff.lines().join("\n");
                        let summary = diff.summary();
                        let title = format!("Снимок каталога: {}", done.name);
                        self.dirsnapshot_diff = Some((done.name.clone(), diff));
                        self.dialog_open(Dialog::report(&title, body, Some(summary)))
                    } else {
                        self.dirsnapshot_last = Some(done.clone());
                        match &done.error {
                            Some(error) => {
                                let _ = self.dialog_open(Dialog::report(
                                    "Снимок каталога",
                                    error.clone(),
                                    Some("не получилось".to_string()),
                                ));
                                Outcome::Error(error.clone())
                            }
                            None => Outcome::Done,
                        }
                    });
                }
                if let Some(done) = finished.dupes.clone() {
                    self.dupes = Some(done.report.clone());
                    self.dupe_cache = done.cache;
                    let summary = done.report.summary();
                    let body = done.report.lines().join("\n");
                    let _ =
                        self.dialog_open(Dialog::report("Одинаковые файлы", body, Some(summary)));
                    return Some(Outcome::Done);
                }
                // Отчёт из рабочего потока — сравнение файлов и каталогов, проверка `.sfv`,
                // разбиение и склейка (аудит 011, A4): окно отчёта, как у сумм. Разбиение и
                // склейка меняли диск — панели перечитываются, итог пишется в `last_op`.
                if let Some(report) = finished.report.clone() {
                    return Some(match report {
                        Ok(done) => {
                            if let Some(selection) = done.selection {
                                return Some(self.apply_selection_done(selection));
                            }
                            if done.refresh {
                                self.refresh_both();
                            }
                            if done.dialog {
                                let _ = self.dialog_open(Dialog::report(
                                    &done.title,
                                    done.body,
                                    done.context,
                                ));
                            }
                            // Итог берётся у движка, а не собирается из счётчика: «прервано посреди»
                            // и «осталось на диске» видны и в `last_op`, и в ответе.
                            match (done.last_op, done.report) {
                                (Some((kind, _)), Some(report)) => {
                                    self.remember_op(kind, report.clone());
                                    report_outcome(&report)
                                }
                                (Some((kind, files)), None) => {
                                    self.remember_op(
                                        kind,
                                        OpReport {
                                            files,
                                            ..OpReport::default()
                                        },
                                    );
                                    Outcome::Done
                                }
                                (None, _) => Outcome::Done,
                            }
                        }
                        Err(error) => Outcome::Error(error.wire()),
                    });
                }
                if let Some(low) = finished.low_space {
                    self.pending_op = Some(PendingOp {
                        kind: finished.kind,
                        moving: finished.moving,
                        remaining: finished.sources.clone(),
                        confirmed: finished.confirmed.clone(),
                        destination: finished.destination.clone(),
                        policy: finished.policy,
                        verify: finished.verify,
                        seen: None,
                    });
                    let root = tn_fs::drives::volume_root(&finished.destination);
                    let dialog = Dialog::low_space(
                        &tn_fs::drives::drive_label(&root),
                        &free_text(low.needed),
                        &free_text(low.available),
                    );
                    return Some(self.dialog_open(dialog));
                }
                match finished.result {
                    Ok(report) => {
                        self.remember_op(finished.kind, report.clone());
                        self.refresh_both();
                        // Убираем только подтверждённо перенесённые элементы. При конфликте один
                        // результат может содержать успешный префикс и остаток; продолжение очереди
                        // получит уже сокращённый буфер, а не повторно вставит эти файлы.
                        if finished.kind == "cut-paste" && !report.moved.is_empty() {
                            let moved: Vec<PathBuf> = report
                                .moved
                                .iter()
                                .map(|(source, _)| source.clone())
                                .collect();
                            let snapshots_match = match (
                                self.clipboard_confirmed.as_ref(),
                                finished.confirmed.as_ref(),
                            ) {
                                (Some(current), Some(finished)) => {
                                    // Сверка по пути — через индексы, а не линейным
                                    // поиском на каждую строку: на большом переносе
                                    // это была квадратичная работа. Первый снимок
                                    // по пути выигрывает, как в прежнем `find`, а
                                    // снимок обязан совпасть целиком, как в `contains`.
                                    let mut current_by_path: HashMap<
                                        &std::path::Path,
                                        Vec<&tn_fs::Confirmed>,
                                    > = HashMap::new();
                                    for item in current {
                                        current_by_path
                                            .entry(item.path.as_path())
                                            .or_default()
                                            .push(item);
                                    }
                                    let mut finished_by_path: HashMap<
                                        &std::path::Path,
                                        &tn_fs::Confirmed,
                                    > = HashMap::new();
                                    for item in finished {
                                        finished_by_path
                                            .entry(item.path.as_path())
                                            .or_insert(item);
                                    }
                                    moved.iter().all(|path| {
                                        finished_by_path.get(path.as_path()).is_some_and(|item| {
                                            current_by_path
                                                .get(item.path.as_path())
                                                .is_some_and(|items| items.contains(item))
                                        })
                                    })
                                }
                                (None, None) => true,
                                _ => false,
                            };
                            if snapshots_match {
                                self.clipboard =
                                    clipboard_after_paste(self.clipboard.take(), &moved);
                                if let Some(clipboard) = &self.clipboard {
                                    if let Some(confirmed) = &mut self.clipboard_confirmed {
                                        let remaining: HashSet<&PathBuf> =
                                            clipboard.paths.iter().collect();
                                        confirmed.retain(|item| remaining.contains(&item.path));
                                    }
                                } else {
                                    self.clipboard_confirmed = None;
                                }
                            }
                        }
                        if let Some(pending) = report.pending.clone() {
                            let index = finished
                                .sources
                                .iter()
                                .position(|path| *path == pending.source)
                                .unwrap_or(0);
                            self.pending_op = Some(PendingOp {
                                kind: finished.kind,
                                moving: finished.moving,
                                remaining: finished.sources[index..].to_vec(),
                                // Снимки едут вместе с остатком: продолжение после конфликта должно
                                // Сверять выбранный элемент, а не имя.
                                confirmed: finished
                                    .confirmed
                                    .as_ref()
                                    .and_then(|all| {
                                        all.get(index..).map(<[tn_fs::Confirmed]>::to_vec)
                                    })
                                    .filter(|slice| !slice.is_empty()),
                                destination: finished.destination.clone(),
                                policy: ConflictPolicy::Ask,
                                verify: finished.verify,
                                seen: pending.seen.clone(),
                            });
                            let dialog = Dialog::conflict(
                                &pending.source.display().to_string(),
                                &pending.destination.display().to_string(),
                                pending.both_dirs,
                            );
                            return Some(self.dialog_open(dialog));
                        }
                        Some(report_outcome(&report))
                    }
                    Err(error) => {
                        self.stats.errors += 1;
                        self.refresh_both();
                        Some(Outcome::Error(error.wire()))
                    }
                }
            }
        }
    }

    /// Есть ли открытый модальный вопрос: инструменты (окна ОС) итогу не мешают —
    /// вопрос ляжет слотом поверх них, а не станет ждать их закрытия.
    fn modal_dialog_open(&self) -> bool {
        self.dialogs
            .iter()
            .any(|slot| slot.dialog.kind.is_modal())
    }

    /// Показать следующий отложенный итог — после того как диалог закрыт ответом.
    pub(crate) fn resume_held_results(&mut self) -> Option<Outcome> {
        if self.modal_dialog_open() {
            return None;
        }
        let finished = self.held_results.pop_front()?;
        self.take_job_result(finished)
    }

    /// Остаток ставится в очередь только после **успеха** первого шага.
    /// Отказ первого файла остаток не пускает, а отчёт говорит, сколько элементов осталось: человек
    /// видит «не сделано», а не «частично» без объяснения.
    fn continue_after_first_step(&mut self, finished: &mut jobs::Finished) {
        let Some(rest) = self.pending_rest.clone() else {
            return;
        };
        if rest.after != finished.id {
            return;
        }
        self.pending_rest = None;
        let went_well = finished.result.as_ref().is_ok_and(|report| {
            report.error.is_none() && report.pending.is_none() && !report.canceled
        });
        if went_well {
            match rest.confirmed {
                Some(confirmed) => {
                    let _ = self.run_transfer_confirmed(
                        rest.kind,
                        rest.moving,
                        confirmed,
                        rest.destination,
                        rest.policy,
                        true,
                        None,
                        rest.verify,
                    );
                }
                None => {
                    let _ = self.run_transfer_seen(
                        rest.kind,
                        &rest.sources,
                        &rest.destination,
                        rest.policy,
                        rest.moving,
                        true,
                        None,
                        rest.verify,
                    );
                }
            }
            return;
        }
        if let Ok(report) = &mut finished.result {
            report.notes.push(format!(
                "остаток не перенесён: {} элемент(ов) — первый шаг не удался",
                rest.sources.len()
            ));
        }
    }

    /// Дождаться, пока очередь опустеет. Возвращает итог последней задачи;
    /// открывшийся диалог обрывает ожидание — иначе агент ждал бы ответа от себя.
    pub fn wait_jobs(&mut self, timeout: Duration) -> Outcome {
        let start = Instant::now();
        loop {
            let _ = self.drain_jobs();
            // Диалог обрывает ожидание: ответ придёт следующей командой, а не от себя.
            if self.dialog().is_some() || self.jobs.open() == 0 {
                return self.take_last_job();
            }
            if start.elapsed() >= timeout {
                return Outcome::Error("timeout".to_string());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Дождаться конкретной отчётной работы по ID. В отличие от `wait_jobs`, не присваивает
    /// вызывающей стороне результат другой задачи из общей очереди. Результат забирается один раз.
    pub fn wait_report_job(
        &mut self,
        id: u64,
        timeout: Duration,
    ) -> Result<jobs::ReportDone, String> {
        let start = Instant::now();
        loop {
            if let Some(finished) = self.jobs.finished_by_id(id) {
                if finished.report.is_none() {
                    return Err(format!("job-no-report: {id}"));
                }
                if let Some(finished) = self.jobs.take_finished(id) {
                    return match finished.report {
                        Some(Ok(done)) => Ok(done),
                        Some(Err(error)) => Err(error.wire()),
                        None => Err(format!("job-no-report: {id}")),
                    };
                }
            }
            while let Some(finished) = self.jobs.poll_one() {
                let target = finished.id == id;
                let result = finished.report.clone();
                let outcome = self.take_job_result(finished);
                if let Some(outcome) = outcome {
                    self.last_job = Some(outcome);
                }
                if target {
                    let Some(result) = result else {
                        return Err(format!("job-no-report: {id}"));
                    };
                    let _ = self.jobs.take_finished(id);
                    return match result {
                        Ok(done) => Ok(done),
                        Err(error) => Err(error.wire()),
                    };
                }
            }
            if !self.jobs.open_ids().contains(&id) {
                return Err(format!("no-such-job: {id}"));
            }
            if start.elapsed() >= timeout {
                return Err("timeout".to_string());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Итог последней законченной задачи — один раз: следующий `wait` не повторяет
    /// ответ, который уже прозвучал.
    pub(crate) fn take_last_job(&mut self) -> Outcome {
        self.last_job.take().unwrap_or(Outcome::Done)
    }

    /// Отмена задачи по номеру: идущую останавливает движок, ждущую снимает очередь.
    pub fn cancel_job(&mut self, id: u64) -> Outcome {
        if self.is_pending_editor_open_job(id) {
            self.invalidate_pending_editor_open();
            return Outcome::Done;
        }
        match self.jobs.cancel(id) {
            Cancel::Unknown => Outcome::Error(format!("no-such-job: {id}")),
            Cancel::Stopping => Outcome::Done,
            Cancel::NeverStarted(finished) => {
                self.take_job_result(*finished).unwrap_or(Outcome::Done)
            }
        }
    }

    /// Пауза не начинает новые задачи; идущая доходит до конца (как в TC).
    pub fn pause_jobs(&mut self) -> Outcome {
        self.jobs.pause();
        Outcome::Done
    }

    pub fn resume_jobs(&mut self) -> Outcome {
        self.jobs.resume();
        Outcome::Done
    }

    pub(crate) fn resolve_conflict(
        &mut self,
        choice: Choice,
        pending: Option<PendingOp>,
    ) -> Outcome {
        let Some(pending) = pending else {
            return Outcome::Error("no-pending-operation".to_string());
        };
        let (policy, apply_all) = match choice {
            Choice::Overwrite => (ConflictPolicy::Overwrite, false),
            Choice::Skip => (ConflictPolicy::Skip, false),
            Choice::KeepBoth => (ConflictPolicy::KeepBoth, false),
            Choice::Merge => (ConflictPolicy::Merge, false),
            Choice::OverwriteAll => (ConflictPolicy::Overwrite, true),
            Choice::SkipAll => (ConflictPolicy::Skip, true),
            other => return Outcome::Error(format!("bad-choice: {}", other.id())),
        };

        let seen = pending.seen.clone();
        // Даже «для всех» сперва применяет ответ к увиденному назначению; только после успеха
        // остальным передаётся общая политика. Снимки выбранных источников сохраняются.
        // Первый элемент идёт своей задачей, а остаток — **после его итога**.
        // Прежде остаток ставился в очередь сразу, двумя независимыми задачами: отказ первого файла
        // не мешал продолжению, и «не сделано» превращалось в «расставили половину»
        let Some(head) = pending.remaining.first().cloned() else {
            return Outcome::Done;
        };
        // Первый шаг идёт по снимку выбора, если он есть: ответ относится к элементу, который
        // человек видел.
        let head_confirmed = pending
            .confirmed
            .as_ref()
            .and_then(|all| all.first().cloned());
        let rest: Vec<PathBuf> = pending.remaining[1..].to_vec();
        let rest_confirmed = pending
            .confirmed
            .as_ref()
            .and_then(|all| all.get(1..).map(<[tn_fs::Confirmed]>::to_vec))
            .filter(|slice| !slice.is_empty());
        let first = match head_confirmed {
            Some(one) => self.run_transfer_confirmed(
                pending.kind,
                pending.moving,
                vec![one],
                pending.destination.clone(),
                policy,
                true,
                seen,
                pending.verify,
            ),
            None => self.run_transfer_seen(
                pending.kind,
                &[head],
                &pending.destination,
                policy,
                pending.moving,
                true,
                seen,
                pending.verify,
            ),
        };
        if rest.is_empty() {
            return first;
        }
        // Остаток ждёт итога первого шага: успех — очередь продолжается, отказ — остаток не едет,
        // а отчёт называет, сколько осталось.
        if let Outcome::Queued(id) = first {
            self.pending_rest = Some(PendingRest {
                after: id,
                kind: pending.kind,
                moving: pending.moving,
                sources: rest,
                confirmed: rest_confirmed,
                destination: pending.destination.clone(),
                policy: if apply_all {
                    policy
                } else {
                    ConflictPolicy::Ask
                },
                verify: pending.verify,
            });
        }
        first
    }

    /// Человек ответил «Да» на предупреждение о нехватке места: запускаем ту же передачу с
    /// `ignore_space = true`.
    pub(crate) fn continue_low_space(&mut self, pending: Option<PendingOp>) -> Outcome {
        let Some(pending) = pending else {
            return Outcome::Error("no-pending-operation".to_string());
        };
        // Продолжение идёт по тем же снимкам выбора, что и сама операция: пока человек отвечал на
        // вопрос о месте, по пути источника мог оказаться другой файл.
        // `ignore_space` при этом не теряется: человек уже согласился продолжать, а снапшоты
        // проверяются отдельно от него.
        if let Some(confirmed) = pending.confirmed.clone() {
            return self.run_transfer_confirmed(
                pending.kind,
                pending.moving,
                confirmed,
                pending.destination.clone(),
                pending.policy,
                true,
                None,
                pending.verify,
            );
        }
        self.run_transfer_opts(
            pending.kind,
            &pending.remaining,
            &pending.destination,
            pending.policy,
            pending.moving,
            true,
            pending.verify,
        )
    }

    /// Общий хвост успешного отчёта: итог, запоминание, перечитывание панелей.
    fn report_and_refresh(&mut self, kind: &'static str, report: &OpReport) -> Outcome {
        let outcome = report_outcome(report);
        self.remember_op(kind, report.clone());
        self.refresh_both();
        outcome
    }

    /// Общий хвост операции: прогон, отчёт, перечитывание панелей.
    pub(crate) fn finish_operation<F>(&mut self, kind: &'static str, run: F) -> Outcome
    where
        F: FnOnce(&CancelToken) -> Result<OpReport, FsError>,
    {
        let cancel = CancelToken::new();
        match run(&cancel) {
            Ok(report) => self.report_and_refresh(kind, &report),
            Err(error) => {
                self.stats.errors += 1;
                self.refresh_both();
                Outcome::Error(error.wire())
            }
        }
    }

    pub(crate) fn after_change(
        &mut self,
        kind: &'static str,
        result: Result<(PathBuf, OpReport), FsError>,
    ) -> Outcome {
        match result {
            Ok((_path, report)) => self.report_and_refresh(kind, &report),
            Err(error) => {
                self.stats.errors += 1;
                Outcome::Error(error.wire())
            }
        }
    }

    pub(crate) fn remember_op(&mut self, kind: &'static str, report: OpReport) {
        self.last_op = Some(LastOp { kind, report });
    }

    /// Глубина журнала отмены: десять шагов — это столько, сколько человек ещё
    /// После операции перечитываются обе панели: источник мог опустеть, назначение —
    /// наполниться. Ждать этот скан некому и незачем: он применяется, когда придёт
    /// (`apply_scans`), а панель до тех пор показывает прежний список.
    pub(crate) fn refresh_both(&mut self) {
        for side in [Side::Left, Side::Right] {
            let path = self.pane(side).location().to_path_buf();
            self.request_scan(side, &path, false, false);
        }
    }
}

/// Что остаётся в буфере обмена после завершившейся вставки.
///
/// Правило узкое намеренно: буфер чистится, только если он всё ещё про **эту**
/// вставку. Пока задача шла, человек мог скопировать или вырезать другое — и старое правило
/// (`self.clipboard = None`, как только хоть один исходный путь исчез) стирало новое содержимое,
/// к которому задача отношения не имела. Оставшиеся исходники остаются вырезанными: повторять
/// вставку — обычное дело, и отнимать её из-за одного исчезнувшего пути нельзя.
fn clipboard_after_paste(
    clipboard: Option<crate::Clipboard>,
    sources: &[std::path::PathBuf],
) -> Option<crate::Clipboard> {
    let mut clipboard = clipboard?;
    // Пути индексируем один раз: проверки «есть в списке» на каждую строку
    // обоих списков иначе линейны с обеих сторон (квадрат на больших буферах).
    let source_set: HashSet<&PathBuf> = sources.iter().collect();
    let path_set: HashSet<&PathBuf> = clipboard.paths.iter().collect();
    if !clipboard.cut || sources.iter().any(|source| !path_set.contains(source)) {
        return Some(clipboard);
    }
    // `Path::exists` следует ссылке и превращает ошибки в false: битая ссылка или
    // недоступный источник не являются доказательством успешного переноса. Обрабатываем и
    // успешный префикс: `PendingRest` продолжит перенос остальной части отдельными задачами.
    clipboard.paths.retain(|path| {
        !source_set.contains(path)
            || match std::fs::symlink_metadata(path) {
                Ok(_) => true,
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
            }
    });
    if clipboard.paths.is_empty() {
        None
    } else {
        Some(clipboard)
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::clipboard_after_paste;
    use crate::Clipboard;
    use std::path::PathBuf;

    fn cut(paths: &[&str]) -> Clipboard {
        Clipboard {
            paths: paths.iter().map(PathBuf::from).collect(),
            cut: true,
        }
    }

    /// Человек вырезал один набор, а вставка другого уже идёт — его новый буфер не трогают.
    #[test]
    fn a_finished_paste_does_not_clear_someone_elses_clipboard() {
        let mine = cut(&["/nowhere/b.txt"]);
        let kept = clipboard_after_paste(Some(mine.clone()), &[PathBuf::from("/nowhere/a.txt")]);
        assert_eq!(kept, Some(mine), "буфер про другой набор остаётся как был");
    }

    /// Копирование (не вырезание) переживает любую вставку: удалять из него нечего.
    #[test]
    fn a_copy_clipboard_is_never_emptied_by_a_paste() {
        let copied = Clipboard {
            paths: vec![PathBuf::from("/nowhere/a.txt")],
            cut: false,
        };
        assert_eq!(
            clipboard_after_paste(Some(copied.clone()), &[PathBuf::from("/nowhere/a.txt")]),
            Some(copied)
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_is_still_a_clipboard_entry() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("tn-clip-dangling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("link");
        symlink(dir.join("missing"), &link).unwrap();
        let selected = Clipboard {
            paths: vec![link.clone()],
            cut: true,
        };
        assert_eq!(
            clipboard_after_paste(Some(selected.clone()), &[link]),
            Some(selected)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Свой вырезанный набор: исчезнувшие пути уходят, оставшиеся остаются вырезанными.
    #[test]
    fn paths_that_are_still_there_stay_cut() {
        let dir = std::env::temp_dir().join(format!("tn-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог");
        let stays = dir.join("stays.txt");
        let gone = dir.join("gone.txt");
        std::fs::write(&stays, b"x").expect("файл");
        let result = clipboard_after_paste(
            Some(Clipboard {
                paths: vec![stays.clone(), gone.clone()],
                cut: true,
            }),
            &[stays.clone(), gone.clone()],
        );
        assert_eq!(
            result.map(|clipboard| clipboard.paths),
            Some(vec![stays]),
            "один исчезнувший путь не отнимает буфер целиком"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Нужен ли этому итогу диалог: вопрос о конфликте, предупреждение о месте, окно отчёта или
/// сводка сумм. Итоги без диалога (замер, поиск, эскизы, быстрый просмотр) разбираются всегда —
/// держать их значило бы остановить прогресс из-за открытого вопроса.
fn result_wants_a_dialog(finished: &jobs::Finished) -> bool {
    if finished.low_space.is_some() || finished.digest.is_some() || finished.dupes.is_some() {
        return true;
    }
    if let Some(Ok(done)) = &finished.report
        && done.dialog
    {
        return true;
    }
    matches!(&finished.result, Ok(report) if report.pending.is_some())
}
