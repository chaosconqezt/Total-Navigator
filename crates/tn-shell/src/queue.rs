//! Очередь задач, слежение, отмена, журнал отмены — методы `Shell` по темам: правила
//! видимости и поля те же, что в `lib.rs`, меняется только адрес.

use super::*;

impl Shell {
    pub(crate) fn transfer(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
    ) -> Outcome {
        if sources.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        self.run_transfer(kind, sources, destination, policy, moving)
    }

    /// Передача ставится в очередь, а не выполняется здесь: поток интерфейса не ждёт
    /// диск (M6, I12). Итог придёт в `drain_jobs` — с `wait` его дождётся агент,
    /// а человек увидит прогресс в строке состояния.
    pub(crate) fn run_transfer(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
    ) -> Outcome {
        self.run_transfer_opts(kind, sources, destination, policy, moving, false)
    }

    pub(crate) fn run_transfer_opts(
        &mut self,
        kind: &'static str,
        sources: &[PathBuf],
        destination: &Path,
        policy: ConflictPolicy,
        moving: bool,
        ignore_space: bool,
    ) -> Outcome {
        let id = self.jobs.enqueue_transfer(
            kind,
            moving,
            sources.to_vec(),
            destination.to_path_buf(),
            policy,
            ignore_space,
        );
        self.stats.scans += 0;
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
    pub(crate) fn take_job_result(&mut self, finished: jobs::Finished) -> Option<Outcome> {
        if let Some(index) = self
            .queued_undo
            .iter()
            .position(|(id, _)| *id == finished.id)
        {
            let (_, plan) = self.queued_undo.remove(index);
            if finished.undo.is_none()
                && finished.result.as_ref().is_ok_and(|report| report.canceled)
            {
                self.undo_log.push(plan);
                self.refresh_both();
                return Some(Outcome::Error("canceled".to_string()));
            }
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
                let items: Vec<String> = report.hits.iter().map(|hit| hit.line_text()).collect();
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
            // Отчёт из рабочего потока — сравнение файлов и каталогов, проверка `.sfv`,
            // разбиение и склейка (аудит 011, A4): окно отчёта, как у сумм. Разбиение и
            // склейка меняли диск — панели перечитываются, итог пишется в `last_op`.
            if let Some(report) = finished.report.clone() {
                return Some(match report {
                    Ok(done) => {
                        if let Some((kind, files)) = done.last_op {
                            self.remember_op(kind, OpReport {
                                files,
                                ..OpReport::default()
                            });
                        }
                        if done.refresh {
                            self.refresh_both();
                        }
                        if done.dialog {
                            let _ = self.dialog_open(Dialog::report(&done.title, done.body, done.context));
                        }
                        Outcome::Done
                    }
                    Err(error) => Outcome::Error(error.wire()),
                });
            }
            if let Some(undone) = finished.undo.clone() {
                self.refresh_both();
                return Some(match (undone.is_clean(), finished.result.as_ref()) {
                    (true, _) => Outcome::Done,
                    (false, _) => Outcome::Error(format!(
                        "undo-partial: {}",
                        undone
                            .failed
                            .first()
                            .map(|(path, why)| format!("{} — {why}", path.display()))
                            .unwrap_or_default()
                    )),
                });
            }
            if let Some(low) = finished.low_space {
                self.pending_op = Some(PendingOp {
                    kind: finished.kind,
                    moving: finished.moving,
                    remaining: finished.sources.clone(),
                    destination: finished.destination.clone(),
                    policy: finished.policy,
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
                    self.remember_undo(finished.kind, &report, finished.trash);
                    self.refresh_both();
                    // Вырезанное переживает вставку только пока она не удалась:
                    // иначе второй Ctrl+V «вернул» бы уже перенесённые файлы.
                    if finished.kind == "cut-paste" && report.pending.is_none() && !report.canceled
                    {
                        let still_there = finished.sources.iter().all(|path| path.exists());
                        if !still_there {
                            self.clipboard = None;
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
                            destination: finished.destination.clone(),
                            policy: ConflictPolicy::Ask,
                        });
                        let dialog = Dialog::conflict(
                            &pending.source.display().to_string(),
                            &pending.destination.display().to_string(),
                            pending.both_dirs,
                        );
                        return Some(self.dialog_open(dialog));
                    }
                    Some(report_outcome(
                        finished.kind,
                        &report,
                        finished.sources.len(),
                    ))
                }
                Err(error) => {
                    self.stats.errors += 1;
                    self.refresh_both();
                    Some(Outcome::Error(error.wire()))
                }
            }
        }
    }

    /// Дождаться, пока очередь опустеет. Возвращает итог последней задачи;
    /// открывшийся диалог обрывает ожидание — иначе агент ждал бы ответа от себя.
    pub fn wait_jobs(&mut self, timeout: Duration) -> Outcome {
        let start = Instant::now();
        loop {
            let _ = self.drain_jobs();
            // Диалог обрывает ожидание: ответ придёт следующей командой, а не от себя.
            if self.dialog.is_some() || self.jobs.open() == 0 {
                return self.take_last_job();
            }
            if start.elapsed() >= timeout {
                return Outcome::Error("timeout".to_string());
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

    pub(crate) fn resolve_conflict(&mut self, choice: Choice) -> Outcome {
        let Some(pending) = self.pending_op.take() else {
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

        if apply_all {
            let remaining = pending.remaining.clone();
            return self.run_transfer_opts(
                pending.kind,
                &remaining,
                &pending.destination,
                policy,
                pending.moving,
                true,
            );
        }

        // Ответ касается одного элемента: он идёт своей задачей, а остаток —
        // следующей. Очередь FIFO, поэтому порядок тот же, и про следующий
        // конфликт движок спросит снова (политика остатка — `Ask`).
        let Some(head) = pending.remaining.first().cloned() else {
            return Outcome::Done;
        };
        let first = self.run_transfer_opts(
            pending.kind,
            &[head],
            &pending.destination,
            policy,
            pending.moving,
            true,
        );
        let rest: Vec<PathBuf> = pending.remaining[1..].to_vec();
        if rest.is_empty() {
            return first;
        }
        self.run_transfer_opts(
            pending.kind,
            &rest,
            &pending.destination,
            ConflictPolicy::Ask,
            pending.moving,
            true,
        );
        first
    }

    /// Человек ответил «Да» на предупреждение о нехватке места: запускаем ту же передачу с
    /// `ignore_space = true`.
    pub(crate) fn continue_low_space(&mut self) -> Outcome {
        let Some(pending) = self.pending_op.take() else {
            return Outcome::Error("no-pending-operation".to_string());
        };
        self.run_transfer_opts(
            pending.kind,
            &pending.remaining,
            &pending.destination,
            pending.policy,
            pending.moving,
            true,
        )
    }

    /// Общий хвост операции: прогон, отчёт, перечитывание панелей. Режим удаления известен здесь,
    /// потому что от него зависит, попадёт ли удалённое в журнал отмены как восстановимое или как
    /// потерянное навсегда.
    pub(crate) fn finish_with_trash<F>(
        &mut self,
        kind: &'static str,
        planned: usize,
        trash: bool,
        run: F,
    ) -> Outcome
    where
        F: FnOnce(&CancelToken) -> Result<OpReport, FsError>,
    {
        let cancel = CancelToken::new();
        match run(&cancel) {
            Ok(report) => {
                let outcome = report_outcome(kind, &report, planned);
                self.remember_op(kind, report.clone());
                self.remember_undo(kind, &report, trash);
                self.refresh_both();
                outcome
            }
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
            Ok((_path, report)) => {
                let outcome = report_outcome(kind, &report, 1);
                self.remember_op(kind, report.clone());
                self.remember_undo(kind, &report, false);
                self.refresh_both();
                outcome
            }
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
    /// помнит, что делал, и столько, сколько не жалко держать в памяти.
    pub(crate) const UNDO_DEPTH: usize = 10;

    /// Записать операцию в журнал отмены.
    /// Решение принимается по отчёту, а не по намерению: половина операции, прерванной конфликтом,
    /// запоминается в `pending_undo` и склеивается с продолжением, а не выдаётся за готовую отмену.
    /// Прерванная отменой операция — не то же самое: в отчёте её сделанное названо (`created`,
    /// `removed`), и отмена по нему вернёт ровно названное. Чего в отчёте нет — остатков
    /// `.tn-part-*`: их убирает человек, и `Ctrl+Z` о них не молчит, а не обещает.
    pub(crate) fn remember_undo(&mut self, kind: &str, report: &OpReport, trash: bool) {
        if report.canceled {
            self.pending_undo = None;
            let plan = UndoPlan::from_report(kind, report, trash);
            if plan.is_empty() {
                // Ничего не успели: обещать нечего, и честный ответ — «вернуть нельзя».
                self.undo_gap = Some(format!("{kind}: прервано, вернуть нельзя"));
                return;
            }
            self.undo_gap = None;
            self.push_undo(plan);
            return;
        }
        let plan = match self.pending_undo.take() {
            Some(mut pending) => {
                pending.merge(UndoPlan::from_report(kind, report, trash));
                pending
            }
            None => UndoPlan::from_report(kind, report, trash),
        };
        if report.pending.is_some() {
            // Ещё не конец: ждём продолжения после ответа в диалоге.
            self.pending_undo = Some(plan);
            return;
        }
        if plan.is_empty() {
            return;
        }
        self.undo_gap = None;
        self.push_undo(plan);
    }

    /// Положить готовый план в журнал, помня про глубину: десять шагов — столько, сколько
    /// человек ещё помнит, что делал.
    fn push_undo(&mut self, plan: UndoPlan) {
        self.undo_log.push(plan);
        if self.undo_log.len() > Self::UNDO_DEPTH {
            self.undo_log.remove(0);
        }
    }

    /// Сколько шагов можно отменить — для строки состояния и `state`.
    pub fn undo_steps(&self) -> usize {
        self.undo_log.len()
    }

    /// Что отменится следующим `Ctrl+Z` — имя операции и сколько путей.
    pub fn undo_next(&self) -> Option<(String, usize, bool)> {
        self.undo_log
            .last()
            .map(|plan| (plan.kind.clone(), plan.item_count(), plan.is_complete()))
    }

    /// `Ctrl+Z`: отменить последнюю операцию. Отмена — такая же файловая работа, поэтому идёт в
    /// очередь: у неё есть прогресс, её можно прервать, и она не держит интерфейс. Пустой журнал —
    /// не «ничего не произошло», а названный ответ агенту.
    pub fn undo(&mut self) -> Outcome {
        let Some(plan) = self.undo_log.pop() else {
            return match &self.undo_gap {
                Some(gap) => Outcome::Error(format!("undo-gap: {gap}")),
                None => Outcome::Error("nothing-to-undo".to_string()),
            };
        };
        // Отменяем то, что можно, и запоминаем, что осталось невозвратным: `Ctrl+Z`
        // не должен делать вид, что вернул всё.
        self.undo_gap = plan.blocked_note();
        let id = self.jobs.enqueue_undo(plan.clone());
        self.queued_undo.push((id, plan));
        Outcome::Queued(id)
    }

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
