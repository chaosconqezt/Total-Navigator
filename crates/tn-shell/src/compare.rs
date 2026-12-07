//! Сравнение, эскизы, быстрый просмотр, буфер, командная строка.

use super::*;

impl Shell {
    /// Миниатюра из кэша — только если отпечаток файла тот же.
    pub fn thumb_of(&self, path: &Path, stamp: Stamp) -> Option<Arc<Thumb>> {
        self.thumbs.get(path, stamp)
    }

    /// `Ctrl+Shift+F1`: «Просмотр эскизов» — режим вида панели. Повторное нажатие возвращает
    /// подробный вид: два состояния, как у `Ctrl+F1`/`Ctrl+F2`, а не третья дверь в никуда.
    pub fn view_thumbnails(&mut self) -> Outcome {
        let side = self.active;
        let view = if self.pane(side).view() == tn_core::pane::ViewMode::Thumbnails {
            tn_core::pane::ViewMode::Detailed
        } else {
            tn_core::pane::ViewMode::Thumbnails
        };
        self.pane_mut(side).set_view(view);
        if view == tn_core::pane::ViewMode::Thumbnails {
            self.sync_thumbs();
        }
        Outcome::Done
    }

    /// «Обновить выбранные эскизы»: забыть кэш отмеченных (или строки под
    /// курсором) и заказать миниатюры заново.
    pub fn thumbs_refresh(&mut self) -> Outcome {
        let entries = self.copy_entries();
        if entries.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        for entry in &entries {
            self.thumbs.forget(entry.path());
            self.thumbs_failed.remove(entry.path());
            self.thumbs_pending.remove(entry.path());
        }
        self.sync_thumbs();
        Outcome::Done
    }

    /// `Ctrl+Q`: включить или выключить быстрый просмотр. Включение сразу заказывает содержимое
    /// строки под курсором; выключение отпускает всё, чтобы память не держала прочитанное зря.
    pub fn quick_toggle(&mut self) -> Outcome {
        if self.quick.on {
            self.quick = QuickState::default();
            return Outcome::Done;
        }
        self.quick = QuickState {
            on: true,
            ..QuickState::default()
        };
        self.sync_quick();
        Outcome::Done
    }

    /// Включить / выключить явно — для протокола (`quick on|off`).
    pub fn quick_set(&mut self, on: bool) -> Outcome {
        if on == self.quick.on {
            return Outcome::Done;
        }
        self.quick_toggle()
    }

    /// Держать быстрый просмотр в согласии с курсором: курсор сдвинулся — заказываем новый файл;
    /// панель ушла из каталога — старое содержимое больше не про что, и оно уходит.
    pub fn sync_quick(&mut self) {
        if !self.quick.on {
            return;
        }
        let pane = self.pane(self.active);
        // Строка `..` — не файл: показывать её содержимое незачем.
        let on_parent = pane
            .rows()
            .get(pane.cursor())
            .is_none_or(|entry| entry.is_parent());
        if on_parent {
            self.quick.view = None;
            self.quick.requested = None;
            return;
        }
        let Some(path) = pane.cursor_path().map(Path::to_path_buf) else {
            self.quick.view = None;
            self.quick.requested = None;
            return;
        };
        if self.quick.requested.as_deref() == Some(path.as_path()) {
            return;
        }
        self.quick.requested = Some(path.clone());
        self.quick.error = None;
        self.jobs.enqueue_quick(path);
    }

    /// Что показывает быстрый просмотр — для протокола и вьюхи.
    pub fn quick_view(&self) -> Option<&tn_fs::quick::QuickView> {
        self.quick.view.as_ref()
    }

    pub fn quick_is_on(&self) -> bool {
        self.quick.on
    }

    /// Заказать миниатюры для того, что видно в режиме эскизов.
    /// Окно строк — `window_rows` от `scroll`: считать эскизы для тысячи файлов незачем, а видимые
    /// должны появиться сразу. Отпечаток берётся из строки панели, поэтому здесь нет ни одного
    /// файлового вызова (I24).
    pub fn sync_thumbs(&mut self) {
        /// Сколько миниатюр заказывать за раз: пачка маленькая, чтобы очередь
        /// не забивалась эскизами перед настоящими операциями.
        const BATCH: usize = 24;
        let window = self.window_rows.max(1);
        let mut wanted: Vec<jobs::ThumbRequest> = Vec::new();
        for side in [Side::Left, Side::Right] {
            if self.pane(side).view() != tn_core::pane::ViewMode::Thumbnails {
                continue;
            }
            let pane = self.pane(side);
            let start = pane.scroll().min(pane.rows().len());
            let end = (start + window).min(pane.rows().len());
            for entry in &pane.rows()[start..end] {
                if entry.is_dir() || entry.is_parent() {
                    continue;
                }
                if wanted.len() >= BATCH {
                    break;
                }
                let path = entry.path().to_path_buf();
                let stamp = Stamp::new(entry.size(), entry.modified());
                if self.thumbs.get(&path, stamp).is_some()
                    || self.thumbs_pending.contains(&path)
                    || self.thumbs_failed.contains_key(&path)
                {
                    continue;
                }
                wanted.push((path, entry.size(), entry.modified()));
            }
        }
        if wanted.is_empty() {
            return;
        }
        for (path, _, _) in &wanted {
            self.thumbs_pending.insert(path.clone());
        }
        self.jobs.enqueue_thumbs(wanted);
    }

    /// Подписи готовых миниатюр: путь и `PNG 640×480 → 96×72`.
    pub fn thumbs_labels(&self) -> Vec<(String, String)> {
        self.thumbs_labels_limited(usize::MAX)
    }

    /// Первые `limit` подписей миниатюр: `state` показывает восемь, а не все —
    /// собирать полный список ради восьми незачем.
    pub fn thumbs_labels_limited(&self, limit: usize) -> Vec<(String, String)> {
        let side = self.active;
        let pane = self.pane(side);
        let mut out = Vec::new();
        for entry in pane.rows() {
            if out.len() >= limit {
                break;
            }
            let stamp = Stamp::new(entry.size(), entry.modified());
            if let Some(thumb) = self.thumb_of(entry.path(), stamp) {
                out.push((entry.path().display().to_string(), thumb.label()));
            }
        }
        out
    }

    /// Почему эскиза нет: отказ виден в `state`, а не молчит.
    pub fn thumbs_failures(&self) -> Vec<(String, String)> {
        self.thumbs_failures_limited(usize::MAX)
    }

    /// Первые `limit` отказов миниатюр — для `state` (там восемь).
    pub fn thumbs_failures_limited(&self, limit: usize) -> Vec<(String, String)> {
        self.thumbs_failed
            .iter()
            .take(limit)
            .map(|(path, why)| (path.display().to_string(), why.clone()))
            .collect()
    }

    /// Строки для «копировать»: отмеченные, а если отметок нет — строка под
    /// курсором. Строка `..` не копируется никогда: это не файл.
    pub(crate) fn copy_entries(&self) -> Vec<tn_core::entry::FileEntry> {
        let pane = self.pane(self.active);
        let marked: Vec<tn_core::entry::FileEntry> = pane
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, _)| pane.is_marked_row(*index))
            .map(|(_, entry)| entry.clone())
            .collect();
        if !marked.is_empty() {
            return marked;
        }
        pane.rows()
            .get(pane.cursor())
            .filter(|entry| !entry.is_parent())
            .cloned()
            .into_iter()
            .collect()
    }

    /// Одно поле строки в том виде, который просили. UNC-поле может отказать:
    /// путь, не представимый строкой точно, в буфер не пишется подменой.
    pub(crate) fn entry_field(
        entry: &tn_core::entry::FileEntry,
        kind: TextKind,
    ) -> Result<String, String> {
        match kind {
            TextKind::Names => Ok(entry.display().to_string()),
            TextKind::Paths => Ok(entry.path().display().to_string()),
            TextKind::Unc => unc_text(entry.path()),
        }
    }

    /// Записать текст в системный буфер. `no-clipboard` — честный отказ без
    /// реализации (протокол, машина без графической сессии).
    pub(crate) fn system_write(
        &mut self,
        kind: &'static str,
        files: usize,
        text: String,
    ) -> Outcome {
        if text.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        match self.system_clipboard.set_text(&text) {
            Ok(()) => {
                self.last_clipboard = Some(text);
                self.last_op = Some(LastOp {
                    kind,
                    report: OpReport {
                        files,
                        ..OpReport::default()
                    },
                });
                Outcome::Done
            }
            Err(error) => Outcome::Error(error),
        }
    }

    /// «Копировать имена файлов…»: строки через перевод строки, без хвостового.
    pub fn clipboard_text(&mut self, kind: TextKind) -> Outcome {
        let entries = self.copy_entries();
        let lines: Result<Vec<String>, String> = entries
            .iter()
            .map(|entry| Self::entry_field(entry, kind))
            .collect();
        match lines {
            Ok(lines) => self.system_write("clipboard-names", entries.len(), lines.join("\n")),
            Err(error) => Outcome::Error(error),
        }
    }

    /// «Копировать в буфер путь источника / получателя».
    ///
    /// Получатель — каталог **второй** панели: именно туда пойдёт копирование.
    pub fn clipboard_dir(&mut self, source: bool) -> Outcome {
        let side = match source {
            true => self.active,
            false => self.active.other(),
        };
        let path = self.pane(side).location().to_path_buf();
        let text = path.display().to_string();
        self.system_write(
            if source {
                "clipboard-source-path"
            } else {
                "clipboard-target-path"
            },
            1,
            text,
        )
    }

    /// Строки «все колонки»: имя (или путь), размер, дата — через табуляцию.
    ///
    /// Колонки те же, что видит подробный вид панели: имя, размер, дата.
    pub(crate) fn columns_text(
        &self,
        entries: &[tn_core::entry::FileEntry],
        kind: TextKind,
    ) -> Result<String, String> {
        let lines: Result<Vec<String>, String> = entries
            .iter()
            .map(|entry| {
                Self::entry_field(entry, kind).map(|name| {
                    let size = if entry.is_dir() {
                        "<dir>".to_string()
                    } else {
                        human_size(entry.size())
                    };
                    let date = entry
                        .modified()
                        .map(format_time)
                        .unwrap_or_else(|| "-".to_string());
                    format!("{name}\t{size}\t{date}")
                })
            })
            .collect();
        lines.map(|lines| lines.join("\n"))
    }

    /// «Копировать содержимое всех колонок…» — в системный буфер.
    pub fn clipboard_columns(&mut self, kind: TextKind) -> Outcome {
        let entries = self.copy_entries();
        match self.columns_text(&entries, kind) {
            Ok(text) => self.system_write("columns-copy", entries.len(), text),
            Err(error) => Outcome::Error(error),
        }
    }

    /// «Сохранить содержимое всех колонок в файл». ANSI-вариант — `\r\n` и
    /// только ASCII: не-ASCII заменяется `?`, как в файле выделения.
    pub fn columns_save(&mut self, ansi: bool) -> Outcome {
        let entries = self.copy_entries();
        if entries.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let side = self.active;
        let location = self.pane(side).location().to_path_buf();
        let target = location.join(if ansi {
            COLUMNS_FILE_ANSI
        } else {
            COLUMNS_FILE
        });
        let columns = match self.columns_text(&entries, TextKind::Names) {
            Ok(columns) => columns,
            Err(error) => return Outcome::Error(error),
        };
        let mut text = String::new();
        for line in columns.split('\n') {
            let line = if ansi {
                line.chars()
                    .map(|ch| if ch.is_ascii() { ch } else { '?' })
                    .collect::<String>()
            } else {
                line.to_string()
            };
            text.push_str(&line);
            text.push_str(if ansi { "\r\n" } else { "\n" });
        }
        let kind = if ansi {
            "columns-save-ansi"
        } else {
            "columns-save"
        };
        let id = self.jobs.enqueue_report(
            kind,
            vec![target.clone()],
            jobs::ReportWork::WriteFile {
                target,
                text,
                kind,
                items: entries.len(),
            },
        );
        Outcome::Queued(id)
    }

    /// «Открыть терминал здесь»: pty не делаем — просим систему открыть её
    /// терминал в каталоге активной панели.
    pub fn open_terminal_here(&mut self) -> Outcome {
        let dir = self.pane(self.active).location().to_path_buf();
        match tn_platform::terminal::open_terminal(&dir) {
            Ok(program) => {
                self.note_simple_op("open-terminal");
                self.terminal_program = Some(program);
                Outcome::Done
            }
            Err(error) => Outcome::Error(error),
        }
    }

    /// Поставить системный буфер (окно — настоящий, тест — `MemoryClipboard`).
    pub fn with_clipboard(mut self, clipboard: Box<dyn SystemClipboard>) -> Self {
        self.system_clipboard = clipboard;
        self
    }

    /// Что ушло в системный буфер последним — для `state` и для тестов.
    pub fn last_clipboard(&self) -> Option<&str> {
        self.last_clipboard.as_deref()
    }

    /// «Сохранить выделение в файл»: обычный режим пишет версионированный JSON-список путей,
    /// чтобы пробелы и переводы строк в именах сохранялись. `ansi` оставляет совместимый старый
    /// построчный ASCII-формат с CRLF; настоящей CP1251 нет, поэтому не-ASCII заменяются на `?`.
    pub fn save_selection_file(&mut self, ansi: bool) -> Outcome {
        let side = self.active;
        let paths = self.pane(side).mark_paths();
        if paths.is_empty() {
            return Outcome::Error("nothing-selected".to_string());
        }
        let target = self.pane(side).location().join(SELECTION_FILE);
        let text = if ansi {
            // Explicit ANSI compatibility mode remains the historical, intentionally lossy form.
            let mut text = String::new();
            for path in &paths {
                let line = path.display().to_string();
                text.extend(line.chars().map(|ch| if ch.is_ascii() { ch } else { '?' }));
                text.push_str("\r\n");
            }
            text
        } else {
            let mut encoded = Vec::with_capacity(paths.len());
            for path in &paths {
                let Some(path) = path.to_str() else {
                    return Outcome::Error("selection-path-not-utf8".to_string());
                };
                encoded.push(path);
            }
            let json = match serde_json::to_string(&encoded) {
                Ok(json) => json,
                Err(error) => return Outcome::Error(format!("selection-encode: {error}")),
            };
            format!("#TN-SELECTION-2\n{json}")
        };
        let kind = "save-selection";
        let id = self.jobs.enqueue_report(
            kind,
            vec![target.clone()],
            jobs::ReportWork::WriteFile {
                target,
                text,
                kind,
                items: paths.len(),
            },
        );
        Outcome::Queued(id)
    }

    /// «Загрузить выделение из файла»: чтение идёт в worker, ответ привязан к панели и вкладке.
    pub fn load_selection_file(&mut self) -> Outcome {
        let side = self.active;
        let location = self.pane(side).location().to_path_buf();
        let source = location.join(SELECTION_FILE);
        let tab_index = match side {
            Side::Left => self.left.active_index(),
            Side::Right => self.right.active_index(),
        };
        let epoch = self.scan_epoch[side.index()];
        let id = self.jobs.enqueue_report(
            "load-selection",
            vec![source.clone()],
            jobs::ReportWork::ReadSelection {
                source,
                side,
                tab_index,
                location,
                epoch,
            },
        );
        Outcome::Queued(id)
    }

    /// «Загрузить выделение из буфера»: наш буфер путей.
    pub fn load_selection_from_clipboard(&mut self) -> Outcome {
        let side = self.active;
        let Some(clipboard) = self.clipboard.as_ref() else {
            return Outcome::Error("clipboard-empty".to_string());
        };
        let paths = clipboard.paths.clone();
        if paths.is_empty() {
            return Outcome::Error("clipboard-empty".to_string());
        }
        let count = self.pane_mut(side).restore_marks(&paths);
        if count == 0 {
            return Outcome::Error("nothing-restored".to_string());
        }
        Outcome::Done
    }

    /// Текст командной строки — для вида и протокола.
    pub fn command_line(&self) -> &str {
        &self.command_line
    }

    /// История ввода — свежие в конце.
    pub fn command_history(&self) -> &[String] {
        &self.command_history
    }

    /// Последний вывод команды.
    pub fn command_output(&self) -> Option<&str> {
        self.command_output.as_deref()
    }

    /// Строка целиком (для протокола и тестов).
    /// Очистить строку ввода: набранное не должно переживать смену задачи.
    pub fn command_line_clear(&mut self) -> Outcome {
        self.command_line.clear();
        self.command_history_index = None;
        Outcome::Done
    }

    pub fn command_line_set(&mut self, text: &str) -> Outcome {
        self.command_line = text.to_string();
        Outcome::Done
    }

    /// «Копировать путь в командную строку»: путь под курсором. В кавычках: путь с пробелами иначе
    /// развалится на аргументы. Если строка не пуста — дописываем через пробел, не затирая набранное.
    pub fn command_line_take_path(&mut self) -> Outcome {
        let Some(entry) = self.pane(self.active).cursor_entry() else {
            return Outcome::Error("empty-pane".to_string());
        };
        let path = entry.path().display().to_string();
        if !self.command_line.is_empty() && !self.command_line.ends_with(' ') {
            self.command_line.push(' ');
        }
        self.command_line.push_str(&quote_command_path(&path));
        Outcome::Done
    }

    /// История командной строки: `-1` — назад, `1` — вперёд.
    pub fn command_line_step(&mut self, delta: isize) -> Outcome {
        if self.command_history.is_empty() {
            return Outcome::Error("history-empty".to_string());
        }
        let last = self.command_history.len() as isize - 1;
        let next = match self.command_history_index {
            Some(index) => (index as isize + delta).clamp(0, last),
            None if delta < 0 => last,
            None => return Outcome::Error("history-empty".to_string()),
        };
        self.command_history_index = Some(next as usize);
        self.command_line = self.command_history[next as usize].clone();
        Outcome::Done
    }

    /// Выполнить строку в каталоге активной панели и показать вывод. Это не «консоль» с pty:
    /// процесс запускается, вывод собирается и показывается отчётом — так видно результат и в окне,
    /// и в протоколе, а интерактивные программы (vim, top) — отдельная задача.
    pub fn command_line_exec(&mut self) -> Outcome {
        let line = self.command_line.trim().to_string();
        if line.is_empty() {
            return Outcome::Error("command-line-empty".to_string());
        }
        let dir = self.pane(self.active).location().to_path_buf();
        let shell = if cfg!(windows) { "cmd" } else { "sh" };
        let flag = if cfg!(windows) { "/C" } else { "-c" };
        let mut child = match std::process::Command::new(shell)
            .arg(flag)
            .arg(&line)
            .current_dir(&dir)
            // Как у `Command::output()`: stdin закрыт, вывод — в трубу, но читаем его сами
            // и с потолком (см. `drain`).
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => return Outcome::Error(format!("command-failed: {error}")),
        };
        // Поток чтения не завёлся — труба закрывается вместе с задачей: вывод теряется, но
        // команда не виснет на полном канале, а код возврата доходит. Это отказ, а не паника (I26).
        let readers = [
            spawn_drain(child.stdout.take()),
            spawn_drain(child.stderr.take()),
        ];
        let status = child.wait();
        let status = match status {
            Ok(status) => status,
            Err(error) => return Outcome::Error(format!("command-failed: {error}")),
        };
        let mut text = String::new();
        for reader in readers {
            let captured = reader
                .and_then(|reader| reader.join().ok())
                .unwrap_or_default();
            let shown = String::from_utf8_lossy(&captured.shown);
            let trimmed = shown.trim_end();
            if !trimmed.is_empty() {
                text.push_str(trimmed);
                text.push('\n');
            }
            if captured.truncated {
                text.push_str(&format!(
                    "… вывод обрезан: показаны первые {} из {}\n",
                    tn_core::units::size_text(captured.shown.len() as u64),
                    tn_core::units::size_text(captured.total)
                ));
            }
        }
        let code = status.code().unwrap_or(-1);
        text.push_str(&format!("код возврата: {code}"));
        self.command_output = Some(text.clone());
        if !self.command_history.iter().any(|item| item == &line) {
            self.command_history.push(line.clone());
            while self.command_history.len() > COMMAND_HISTORY_LIMIT {
                self.command_history.remove(0);
            }
        }
        self.command_history_index = None;
        self.note_simple_op("command");
        self.dialog_open(Dialog::report(
            &format!("Команда: {line}"),
            text,
            Some(dir.display().to_string()),
        ))
    }

    /// Открыть каталог под курсором новой вкладкой указанной панели (`Ctrl+←`/`Ctrl+→` в TC);
    /// вкладка становится активной, как и `Ctrl+T`. Под курсором файл — открывается его каталог,
    /// иначе команда была бы привязана к виду строки.
    pub fn open_tab_on(&mut self, side: Side) -> Outcome {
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
        self.tabs_mut(side).open(path.clone());
        match self.load(side, &path, false) {
            Ok(()) => Outcome::Done,
            Err(error) => Outcome::Error(error.wire()),
        }
    }
}

/// Представить путь как один аргумент для shell. POSIX одинарные кавычки защищают
/// метасимволы, а апостроф внутри кодируется как `'\''`. `cmd.exe` имеет отдельную
/// грамматику и остаётся открытым ограничением I.9.
fn quote_command_path(path: &str) -> String {
    #[cfg(windows)]
    {
        format!("\"{}\"", path.replace('\"', "\"\""))
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// Сколько вывода команды удерживается в памяти на каждый поток (stdout, stderr). Дальше команда
/// читается «в никуда» — иначе она встала бы на полном канале, — но в отчёт попадает ровно
/// столько. `Command::output()` копил всё: `find /` или `cat` гигабайтного файла задавали объём
/// памяти процесса, и это было единственное место, где его определяет чужой процесс.
pub(crate) const COMMAND_OUTPUT_CAP: usize = 64 * 1024;

/// Что осталось от потока вывода: первые `COMMAND_OUTPUT_CAP` байт и честный счётчик остального.
#[derive(Default)]
struct Captured {
    shown: Vec<u8>,
    total: u64,
    truncated: bool,
}

fn spawn_drain<R: std::io::Read + Send + 'static>(
    pipe: Option<R>,
) -> Option<std::thread::JoinHandle<Captured>> {
    std::thread::Builder::new()
        .name("tn-command-output".to_string())
        .spawn(move || drain(pipe))
        .ok()
}

/// Читать трубу до конца, удерживая первые `COMMAND_OUTPUT_CAP` байт: остаток считается и
/// выбрасывается — иначе команда встала бы на полном канале и никогда не закончилась.
fn drain<R: std::io::Read>(pipe: Option<R>) -> Captured {
    let mut captured = Captured::default();
    let Some(mut pipe) = pipe else {
        return captured;
    };
    let mut buffer = [0u8; 8192];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                captured.total += read as u64;
                let room = COMMAND_OUTPUT_CAP.saturating_sub(captured.shown.len());
                if room == 0 {
                    captured.truncated = true;
                } else {
                    captured.shown.extend_from_slice(&buffer[..room.min(read)]);
                    if read > room {
                        captured.truncated = true;
                    }
                }
            }
        }
    }
    captured
}

#[cfg(test)]
mod command_path_quote_tests {
    #[cfg(unix)]
    use super::quote_command_path;

    #[cfg(unix)]
    #[test]
    fn posix_path_quote_treats_shell_metacharacters_as_literal_data() {
        assert_eq!(quote_command_path("a $(id); 'b"), r#"'a $(id); '\''b'"#);
    }
}
