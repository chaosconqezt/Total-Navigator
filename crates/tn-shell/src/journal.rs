//! Журнал операций на диске — чтобы после падения знать, что успело начаться (`FM-62`).
//!
//! Две записи на операцию: `intent` до первого байта и `result` после. Между ними падение и
//! означает «прервано». Журнал — **отчёт, а не обещание отмены**: `Ctrl+Z` для файловых операций
//! выпилен (заход 77), автоматического откатa нет и не будет — решает человек.
//!
//! Решения по вилкам карточки (приняты человеком 03.12):
//! - **A:** журнал живёт в каталоге настроек (`config::dir()`): один путь на приложение уже есть;
//! - **B:** журналируются долгие операции — копия, перенос, удаление, сборка и разбиение частей;
//!   создание файла не журналируется: цена записи больше пользы;
//! - **C:** блок восстановления виден в `state` только когда есть что разбирать.
//!
//! Хранится только то, что можно перепроверить: пути, вид операции, время и pid. Содержимое файлов
//! не пишется никогда. Запись идёт через `write_all` + `sync_data`: без `fsync` «журнал на диске» —
//! обещание без доказательства, а плата — один `sync` на операцию, не на файл.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Имя файла журнала в каталоге настроек.
pub(crate) const JOURNAL_NAME: &str = "operations.jsonl";
<<<<<<< HEAD
/// Предел размера: больше — из начала уходят только **завершённые** старые строки.
/// Подрезка идёт только на Unix (ниже — почему), поэтому на прочих ОС пределы никто не читает;
/// тесты формата журнала их всё равно держат.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) const JOURNAL_LIMIT: u64 = 1024 * 1024;
/// Предел возраста: старше — тоже только завершённые строки. Незавершённое не стареет.
#[cfg_attr(not(unix), allow(dead_code))]
=======
/// Прежний целевой предел: используется для проверки сохранения большого журнала.
#[cfg(test)]
pub(crate) const JOURNAL_LIMIT: u64 = 1024 * 1024;
/// Прежний целевой возраст: старые неразрешённые записи по-прежнему видны.
#[cfg(test)]
>>>>>>> d563ceb3b9dce1ca7384a4759d7b5f45597e259b
pub(crate) const JOURNAL_AGE: u64 = 30 * 24 * 60 * 60;

/// Случайный ключ новых намерений. Номер виден пользователю, полный токен связывает итог.
/// Коллизия 128 случайных битов маловероятна, но не является математическим доказательством.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub id: u64,
    nonce: [u8; 16],
}

impl Key {
    pub(crate) fn generate() -> Option<Self> {
        Self::generate_with(|bytes| getrandom::fill(bytes).is_ok())
    }

    fn generate_with(fill: impl FnOnce(&mut [u8]) -> bool) -> Option<Self> {
        let mut nonce = [0u8; 16];
        if !fill(&mut nonce) { return None; }
        let mut id_bytes = [0u8; 8];
        id_bytes.copy_from_slice(&nonce[..8]);
        Some(Self { id: u64::from_le_bytes(id_bytes) & ((1u64 << 53) - 1), nonce })
    }

    pub(crate) fn token(self) -> String {
        self.nonce.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// Некорректный токен сохраняется в отчёте, но никогда не связывается с результатом.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Legacy,
    Tagged(String),
    Invalid(Value),
}

fn parse_token(value: &Value) -> Token {
    match value.get("token") {
        None => Token::Legacy,
        Some(Value::String(text)) if text.len() == 32 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => Token::Tagged(text.clone()),
        Some(other) => Token::Invalid(other.clone()),
    }
}

fn result_state(value: &Value) -> Option<&str> {
    value["state"].as_str().filter(|state| matches!(*state, "done" | "failed" | "partial" | "canceled" | "pending" | "cleaned"))
}

fn matches_result(id: u64, token: &Token, value: &Value) -> bool {
    if value["id"].as_u64() != Some(id) { return false; }
    match (token, parse_token(value)) {
        (Token::Legacy, Token::Legacy) => true,
        (Token::Tagged(a), Token::Tagged(b)) => *a == b,
        _ => false,
    }
}

/// Запись «собираюсь делать». Пишется **до** первого байта операции.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Intent {
    pub id: u64,
    pub token: Token,
    pub op: String,
    pub sources: Vec<PathBuf>,
    pub destination: Option<PathBuf>,
    pub trash: bool,
    /// Секунды от `UNIX_EPOCH`: время операции.
    pub at: u64,
    pub pid: u32,
}

/// Операция, которая началась и не закончилась: падение между `intent` и `result`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interrupted {
    pub intent: Intent,
}

impl Interrupted {
    /// Что известно по путям: существует ли источник, назначение, есть ли временные части.
    /// Никаких догадок: чего не знаем — так и пишем.
    pub(crate) fn known(&self) -> Known {
        let mut sources_left = 0;
        let mut sources_unknown = 0;
        for source in &self.intent.sources {
            match path_presence(source) {
                Some(true) => sources_left += 1,
                Some(false) => {},
                None => sources_unknown += 1,
            }
        }
        let destination = self.intent.destination.as_deref().map(path_presence);
        let destination_exists = destination == Some(Some(true));
        let destination_unknown = destination == Some(None);
        let parts = self
            .intent
            .destination
            .as_ref()
            .map(|destination| tn_fs::ops::leftover_parts(destination))
            .unwrap_or_default();
        Known {
            sources_total: self.intent.sources.len(),
            sources_left,
            sources_unknown,
            destination_exists,
            destination_unknown,
            parts,
        }
    }
}

/// Сама запись, включая висящую ссылку; ошибка доступа — неизвестно, а не отсутствие.
fn path_presence(path: &Path) -> Option<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Some(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Что видно по путям сейчас.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Known {
    pub sources_total: usize,
    /// Сколько имён источников сейчас существует; это не доказывает их идентичности.
    pub sources_left: usize,
    pub sources_unknown: usize,
    pub destination_exists: bool,
    pub destination_unknown: bool,
    pub parts: Vec<PathBuf>,
}

/// Запись истории: одна операция, как её след в журнале (`FM-82`). `state` — то слово, которое
/// записал итог (`done`, `failed`, `cleaned`, …) или отметку `dismissed`; `None` — итога нет.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryEntry {
    pub id: u64,
    pub token: Token,
    pub op: String,
    pub sources: Vec<PathBuf>,
    pub destination: Option<PathBuf>,
    pub trash: bool,
    pub at: u64,
    pub pid: u32,
    pub state: Option<String>,
}

impl HistoryEntry {
    /// Итог словом — одним для журнала, отчёта и протокола. Незавершённое называется
    /// «итог не записан», а не догадкой о завершении операции.
    pub(crate) fn mark(&self) -> &'static str {
        match self.state.as_deref() {
            None => "итог не записан",
            Some("done") => "сделано",
            Some("failed") => "остановлено",
            Some("cleaned") => "остатки убраны; исход операции неизвестен",
            Some("canceled") => "отменено",
            Some("partial") => "частично",
            Some("pending") => "ожидало решения; продолжение неизвестно",
            Some("dismissed") => "скрыто человеком; исход неизвестен",
            Some(_) => "итог записан",
        }
    }

    /// Скрытие отчёта не является итогом: поздний итог всё ещё относится к этому намерению.
    fn awaits_result(&self) -> bool {
        self.interrupted() || self.state.as_deref() == Some("dismissed")
    }

    /// Частичный итог требует ручной проверки: подробный отчёт в журнал не записывается.
    pub(crate) fn interrupted(&self) -> bool {
        self.state.is_none() || matches!(self.state.as_deref(), Some("pending" | "cleaned" | "partial"))
    }
}

/// Предел того, что показывается в истории: журнал может быть на мегабайт, а человеку нужен
/// обзор. Берём **свежее**; всё, что не влезло, — не «потеряно», оно в журнале.
pub(crate) const HISTORY_SHOWN: usize = 200;

/// Журнал: файл и каталог. Пишется только из `tn-shell`, `tn-fs` остаётся чистым движком.
#[derive(Clone, Debug)]
pub(crate) struct Journal {
    path: PathBuf,
    /// `false` — журнал недоступен (нет прав, нет каталога): работа идёт, но без записи.
    writable: bool,
}

// Linux умеет открывать именно проверенную запись без перехода по последней ссылке.
// На остальных платформах прежний путь остаётся с гонкой; доверенный каталог обязателен.
#[cfg(target_os = "linux")]
fn open_journal_read(path: &Path) -> std::io::Result<std::fs::File> {
    tn_fs::ops::open_regular_nofollow_read(path)
}

#[cfg(not(target_os = "linux"))]
fn open_journal_read(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

#[cfg(target_os = "linux")]
fn open_journal_append(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    tn_fs::ops::open_regular_nofollow_append(path, create)
}

#[cfg(not(target_os = "linux"))]
fn open_journal_append(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().create(create).read(true).append(true).open(path)
}

impl Journal {
    /// Журнал в каталоге настроек — там же, где клавиши и прочие настройки (вилка A).
    pub(crate) fn open() -> Self {
        Self::at(tn_fs::config::dir().join(JOURNAL_NAME))
    }

    /// Журнал по явному пути: так его видят тесты, и так человек может убрать файл руками.
    /// Каталог здесь не создаётся: открытие оболочки не имеет права оставлять следов,
    /// каталог появляется при первой записи.
    pub(crate) fn at(path: PathBuf) -> Self {
        Journal {
            path,
            writable: true,
        }
    }

    /// Молчащий журнал: путь есть, записи нет. Так живут тесты — они не пишут в конфиг
    /// человека, а свой путь ставят себе сами.
    pub(crate) fn muted() -> Self {
        Journal {
            path: std::env::temp_dir().join(format!("tn-journal-{}-{JOURNAL_NAME}", std::process::id())),
            writable: false,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn enabled(&self) -> bool {
        self.writable
    }

    /// Отсутствующий файл ещё не означает ошибку; остальные ошибки нельзя выдавать за пустоту.
    fn read(&self) -> std::io::Result<String> {
        match open_journal_read(&self.path) {
            Ok(mut file) => {
                let mut text = String::new();
                file.read_to_string(&mut text)?;
                Ok(text)
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    /// Повреждённая строка может быть намерением, результатом или отметкой. Её нельзя
    /// молча превращать в доказательство того, что незавершённых операций нет.
    fn damaged_lines(text: &str) -> usize {
        text.lines().filter(|line| {
            if line.trim().is_empty() { return false; }
            let Ok(value) = serde_json::from_str::<Value>(line) else { return true; };
            match value["kind"].as_str() {
                Some("intent") => parse_intent(&value).is_none()
                    || matches!(parse_token(&value), Token::Invalid(_))
                    || value.get("sources").is_some_and(|sources| sources.as_array()
                        .is_none_or(|items| items.iter().any(|item| !item.is_string())))
                    || value.get("op").is_some_and(|op| !op.is_string())
                    || value.get("destination").is_some_and(|destination| !destination.is_null() && !destination.is_string())
                    || value.get("trash").is_some_and(|trash| !trash.is_boolean())
                    || value.get("at").is_some_and(|at| at.as_u64().is_none())
                    || value.get("pid").is_some_and(|pid| pid.as_u64().and_then(|pid| u32::try_from(pid).ok()).is_none()),
                Some("result") => value["id"].as_u64().is_none() || result_state(&value).is_none()
                    || matches!(parse_token(&value), Token::Invalid(_)),
                Some("dismiss") => parse_dismiss_target(&value["target"]).is_none(),
                _ => true,
            }
        }).count()
    }

    pub(crate) fn damaged_count(&self) -> std::io::Result<usize> {
        Ok(Self::damaged_lines(&self.read()?))
    }

    /// Записать намерение. `false` — записать не удалось; операция из-за этого не отменяется:
    /// отсутствие журнала не должно мешать человеку работать.
    pub(crate) fn intent(&self, intent: &Intent) -> bool {
        let mut value = intent_value(intent);
        value["kind"] = json!("intent");
        self.append(value)
    }

    /// Записать итог: операция закончилась (успехом, отказом или отменой — это видно по `state`).
    #[cfg(test)]
    pub(crate) fn result(&self, id: u64, state: &str) -> bool {
        self.append(json!({"kind": "result", "id": id, "state": state, "at": now()}))
    }

    pub(crate) fn result_key(&self, key: Key, state: &str) -> bool {
        self.append(json!({"kind":"result", "id":key.id, "token":key.token(), "state":state, "at":now()}))
    }

    /// Неоконченные намерения, включая скрытые: скрытие не должно менять сопоставление итогов.
    fn unresolved_text(text: &str) -> Vec<(Intent, bool)> {
        let mut open: Vec<(Intent, bool)> = Vec::new();
        let mut legacy_seen: HashMap<u64, usize> = HashMap::new();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else { continue; };
            match value["kind"].as_str() {
                Some("intent") => {
                    if let Some(intent) = parse_intent(&value) {
                        if intent.token == Token::Legacy {
                            *legacy_seen.entry(intent.id).or_default() += 1;
                        }
                        // Возраст не доказывает, что операция закончилась или остатки убраны.
                        open.push((intent, false));
                    }
                }
                Some("result") if result_state(&value).is_some_and(|state| state != "pending" && state != "cleaned" && state != "partial") => {
                    // После повторного старого ID итог мог прийти от предыдущей операции,
                    // даже если она уже закрыта. Лучше оставить исход неизвестным.
                    if matches!(parse_token(&value), Token::Legacy)
                        && value["id"].as_u64().is_some_and(|id| legacy_seen.get(&id).copied().unwrap_or(0) > 1)
                    { continue; }
                    let candidates: Vec<usize> = open.iter().enumerate()
                        .filter_map(|(index, (intent, _))| matches_result(intent.id, &intent.token, &value).then_some(index))
                        .collect();
                    if candidates.len() == 1 { open.remove(candidates[0]); }
                }
                Some("dismiss") => {
                    if let Some(target) = parse_dismiss_target(&value["target"]) {
                        let candidates: Vec<usize> = open.iter().enumerate()
                            .filter_map(|(index, (intent, _))| (intent == &target).then_some(index))
                            .collect();
                        if candidates.len() == 1 { open[candidates[0]].1 = true; }
                    }
                }
                _ => {}
            }
        }
        open
    }

    fn unresolved(&self) -> std::io::Result<Vec<(Intent, bool)>> {
        Ok(Self::unresolved_text(&self.read()?))
    }

    /// Один снимок для списка и подтверждения: даже идентичное повторное намерение после вопроса
    /// не подменяет увиденное. При любом изменении журнала до ответа потребуется новый вопрос.
    pub(crate) fn dismiss_view(&self) -> std::io::Result<(Vec<Interrupted>, String)> {
        let text = self.read()?;
        let visible = Self::unresolved_text(&text).into_iter()
            .filter_map(|(intent, hidden)| (!hidden).then_some(Interrupted { intent }))
            .collect();
        Ok((visible, text))
    }

    /// Скрытые записи остаются в журнале и участвуют в связывании итогов, но не в отчёте.
    pub(crate) fn interrupted(&self) -> std::io::Result<Vec<Interrupted>> {
        Ok(self.unresolved()?.into_iter().filter_map(|(intent, hidden)| {
            (!hidden).then_some(Interrupted { intent })
        }).collect())
    }

    pub(crate) fn has_hidden(&self) -> std::io::Result<bool> {
        Ok(self.unresolved()?.iter().any(|(_, hidden)| *hidden))
    }

    /// Под кооперативным замком ещё раз сверить показанное намерение и дописать только отметку
    /// скрытия; файл операции не меняется, окончания операции эта отметка не доказывает.
    pub(crate) fn dismiss(&self, expected: &Intent, shown: &str) -> Result<(), &'static str> {
        if !self.writable { return Err("recovery-journal-unavailable"); }
        if expected.pid == std::process::id() { return Err("recovery-current-process"); }
        let Some(_guard) = self.try_write_lock() else { return Err("recovery-journal-busy"); };
        let current = self.read().map_err(|_| "recovery-journal-read-failed")?;
        if current != shown { return Err("recovery-changed"); }
        if Self::damaged_lines(&current) > 0 { return Err("recovery-journal-corrupt"); }
        let open = Self::unresolved_text(&current);
        let matches: Vec<_> = open.iter().filter(|(intent, _)| intent == expected).collect();
        match matches.as_slice() {
            [(_, false)] => {}
            [] => return Err("recovery-changed"),
            [_] => return Err("recovery-already-dismissed"),
            _ => return Err("recovery-ambiguous"),
        }
        let value = json!({"kind":"dismiss", "at":now(), "target":intent_value(expected)});
        if !self.append_locked_with_sync(value, |file| file.sync_data(), Some(&current)) {
            return Err("recovery-journal-write-failed");
        }
        Ok(())
    }

    /// История операций — **только чтение** (`FM-82`): ни одной записи, ни одного изменения на диске.
    /// Свежее сверху; старые записи и битые строки отбрасываются так же, как при разборе аварии.
    pub(crate) fn history(&self) -> std::io::Result<Vec<HistoryEntry>> {
        let text = self.read()?;
        let mut entries: Vec<HistoryEntry> = Vec::new();
        let mut legacy_seen: HashMap<u64, usize> = HashMap::new();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if value["kind"].as_str() == Some("dismiss") {
                if let Some(target) = parse_dismiss_target(&value["target"]) {
                    let matches: Vec<usize> = entries.iter().enumerate()
                        .filter_map(|(index, entry)| (entry.awaits_result()
                            && entry.id == target.id && entry.token == target.token && entry.pid == target.pid && entry.at == target.at
                            && entry.op == target.op && entry.sources == target.sources
                            && entry.destination == target.destination && entry.trash == target.trash)
                            .then_some(index))
                        .collect();
                    if matches.len() == 1 { entries[matches[0]].state = Some("dismissed".to_string()); }
                }
                continue;
            }
            let Some(id) = value["id"].as_u64() else { continue; };
            match value["kind"].as_str() {
                Some("intent") => {
                    if parse_token(&value) == Token::Legacy {
                        *legacy_seen.entry(id).or_default() += 1;
                    }
                    entries.push(HistoryEntry {
                        id,
                        token: parse_token(&value),
                        op: value["op"].as_str().unwrap_or("?").to_string(),
                        sources: value["sources"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| item.as_str())
                                    .map(PathBuf::from)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        destination: value["destination"].as_str().map(PathBuf::from),
                        trash: value["trash"].as_bool().unwrap_or(false),
                        at: value["at"].as_u64().unwrap_or(0),
                        pid: value["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).unwrap_or(0),
                        state: None,
                    });
                }
                Some("result") if result_state(&value).is_some() => {
                    if matches!(parse_token(&value), Token::Legacy)
                        && legacy_seen.get(&id).copied().unwrap_or(0) > 1
                    { continue; }
                    let candidates: Vec<usize> = entries.iter().enumerate()
                        .filter_map(|(index, entry)| {
                            (entry.awaits_result() && matches_result(entry.id, &entry.token, &value)).then_some(index)
                        })
                        .collect();
                    if candidates.len() == 1 {
                        let entry = &mut entries[candidates[0]];
                        let state = value["state"].as_str();
                        if !(entry.state.as_deref() == Some("dismissed") && matches!(state, Some("pending" | "cleaned" | "partial"))) {
                            entry.state = state.map(str::to_string);
                        }
                    }
                }
                _ => {}
            }
        }
        entries.reverse();
        entries.truncate(HISTORY_SHOWN);
        Ok(entries)
    }

    /// Неблокирующая межпроцессная блокировка для записи. Файл блокировки не
    /// переименовываем и не удаляем: иначе два процесса могли бы запереть разные inode.
    fn try_write_lock(&self) -> Option<std::fs::File> {
        let file = open_journal_append(&self.path.with_extension("jsonl.lock"), true).ok()?;
        file.try_lock().ok()?;
        Some(file)
    }

    /// Подрезка журнала: сверху вниз по возрасту и по размеру, **только завершённые** строки.
    ///
    /// События не теряются молча: если в журнале есть что-то, чей исход ещё не решён, подрезка
    /// отказывается целиком — незавершённое или скрытое намерение, намерение без токена (старый
    /// формат, где итог мог быть приписан не той операции), повреждённая или неизвестная строка.
    /// Всё это живёт, пока человек не разберёт его в `recovery`; пределы 1 МиБ и 30 дней
    /// действуют только там, где терять нечего.
    ///
    /// Путь открывается проверенным дескриптором до замка: ссылка, каталог или чужой inode под
    /// именем журнала означают «не подрезаем и следов не оставляем» (файла блокировки тоже нет).
    /// Замена идёт через временное имя, а перед `rename` имя ещё раз сверяется с открытым
    /// файлом. Проверка не атомарна с `rename`: подмена между этими шагами не исключена
    /// (`docs/FS-SAFETY.md`), как и у любой записи по имени.
    pub(crate) fn trim(&self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // Журнала нет — нет и вопроса; открытие без последней ссылки не оставляет следов.
            let Ok(mut file) = open_journal_read(&self.path) else { return };
            let Ok(opened) = file.metadata() else { return };
            if !opened.is_file() { return; }
            let Ok(named) = std::fs::symlink_metadata(&self.path) else { return };
            // Ровно тот же файл, что открыли: ссылку, каталог и подменённое имя не трогаем.
            if !named.file_type().is_file()
                || named.dev() != opened.dev()
                || named.ino() != opened.ino()
            {
                return;
            }
            let mut text = String::new();
            if file.read_to_string(&mut text).is_err() { return; }
            if !Self::trimmable(&text) { return; }
            let Some(body) = Self::trimmed_body(&text, opened.len()) else { return };
            let expected = (opened.dev(), opened.ino());
            // Замок берём только когда есть что заменять: подрезка не создаёт файлов зря.
            let Some(_guard) = self.try_write_lock() else { return };
            let _ = self.replace(&body, expected);
        }
        // На остальных ОС открытие следует ссылкам и inode не сверить: журнал остаётся как есть.
        // Лучше растущий журнал, чем подрезка чужого файла.
    }

    /// Есть ли в журнале строки, которые нельзя терять. Пока они есть, подрезка не идёт.
    ///
    /// Решается не по «важности» отдельной строки, а по тому, можно ли резать **начало**:
    /// намерение всегда старше своего итога, поэтому срез с начала и отбор по возрасту не
    /// отрывают итог от намерения. Остаются только два запрета: незавершённое (его ещё будут
    /// разбирать) и неразобранное (повреждённые и неизвестные строки — их тоже разбирают вручную,
    /// а не выбрасывают по размеру файла).
    #[cfg(unix)]
    fn trimmable(text: &str) -> bool {
        Self::unresolved_text(text).is_empty() && Self::damaged_lines(text) == 0
    }

    /// Новое тело журнала или `None`, если резать нечего. Свежее — в конце файла, поэтому
    /// по размеру режется начало.
    #[cfg(unix)]
    fn trimmed_body(text: &str, size: u64) -> Option<String> {
        let limit = now().saturating_sub(JOURNAL_AGE);
        let too_big = size > JOURNAL_LIMIT;
        let fresh: Vec<&str> = text
            .lines()
            .filter(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .and_then(|value| value["at"].as_u64())
                    .is_some_and(|at| at >= limit)
            })
            .collect();
        if !too_big && fresh.len() == text.lines().count() { return None; }
        let mut bytes = fresh.iter().map(|line| line.len() + 1).sum::<usize>();
        let mut first = 0;
        while first + 1 < fresh.len() && bytes as u64 > JOURNAL_LIMIT {
            bytes -= fresh[first].len() + 1;
            first += 1;
        }
        let mut body = fresh[first..].join("\n");
        if !body.is_empty() { body.push('\n'); }
        Some(body)
    }

    /// Переписать журнал целиком (подрезка). Временное имя занимается эксклюзивно, старое
    /// подменённое имя не затирается; перед `rename` имя ещё раз сверяется с открытым файлом.
    #[cfg(unix)]
    fn replace(&self, body: &str, expected: (u64, u64)) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            for _ in 0..64 {
                let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
                let spare = self.path.with_extension(format!("jsonl.tmp-{}-{suffix}", std::process::id()));
                let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&spare) {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                };
                let result = file.write_all(body.as_bytes()).and_then(|()| file.sync_all());
                drop(file);
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&spare);
                    return Err(error);
                }
                // Имя журнала могло быть подменено, пока мы писали: тогда временное имя убираем,
                // а чужой файл оставляем нетронутым.
                let same = std::fs::symlink_metadata(&self.path).is_ok_and(|named| {
                    named.file_type().is_file()
                        && named.dev() == expected.0
                        && named.ino() == expected.1
                });
                if !same {
                    let _ = std::fs::remove_file(&spare);
                    return Err(std::io::Error::other("журнал по имени изменился; подрезка отменена"));
                }
                return std::fs::rename(&spare, &self.path);
            }
            Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "не удалось занять временное имя журнала"))
        }
        #[cfg(not(unix))]
        { let _ = (body, expected); Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "подрезка журнала на этой ОС не поддержана")) }
    }

    /// Неблокирующая межпроцессная блокировка для записи. Файл блокировки не
    /// переименовываем и не удаляем: иначе два процесса могли бы запереть разные inode.
    fn try_write_lock(&self) -> Option<std::fs::File> {
        let file = open_journal_append(&self.path.with_extension("jsonl.lock"), true).ok()?;
        file.try_lock().ok()?;
        Some(file)
    }

    /// Автоматическая подрезка временно отключена: переназначаемые пути журнала или
    /// временной части могут быть подменены между проверкой и `rename`/удалением. Лучше
    /// не ограничивать рост журнала, чем без вопроса заменить чужую запись на старте.
    pub(crate) fn trim(&self) {}

    /// Дописать строку и сбросить её на диск.
    fn append(&self, value: Value) -> bool {
        self.append_with_sync(value, |file| file.sync_data())
    }

    fn append_with_sync<F>(&self, value: Value, sync: F) -> bool
    where
        F: FnOnce(&std::fs::File) -> std::io::Result<()>,
    {
        if !self.writable {
            return false;
        }
        // Каталог журнала создаётся при первой записи: `open` не должен ничего менять на диске.
        if let Some(dir) = self.path.parent()
            && std::fs::create_dir_all(dir).is_err()
        {
            return false;
        }
        // Не ждём занятый замок в потоке оболочки: запись не подтверждена и будет предупреждение.
        let Some(_guard) = self.try_write_lock() else { return false; };
        self.append_locked_with_sync(value, sync, None)
    }

    /// Вызывается только при удерживаемой блокировке журнала.
    fn append_locked_with_sync<F>(&self, value: Value, sync: F, expected: Option<&str>) -> bool
    where
        F: FnOnce(&std::fs::File) -> std::io::Result<()>,
    {
        let Ok(mut file) = open_journal_append(&self.path, expected.is_none()) else { return false; };
        // Для скрытия сравниваем показанное с тем же дескриптором, в который пойдёт отметка.
        // Это не исключает параллельные записи некооперативного процесса после сравнения.
        if let Some(expected) = expected {
            let mut contents = String::new();
            if file.seek(SeekFrom::Start(0)).is_err() || file.read_to_string(&mut contents).is_err()
                || contents != expected
            {
                return false;
            }
        }
        // После обрыва последняя строка может не иметь перевода строки. Следующая запись
        // не должна приклеиваться к ней и исчезать при разборе. Осмотр и дописывание идут
        // под одним кооперативным замком; если хвост прочитать нельзя, запись не подтверждаем.
        let Ok(length) = file.metadata().map(|metadata| metadata.len()) else { return false; };
        let mut line = String::new();
        if length > 0 {
            if file.seek(SeekFrom::End(-1)).is_err() { return false; }
            let mut last = [0u8; 1];
            if file.read_exact(&mut last).is_err() { return false; }
            if last[0] != b'\n' { line.push('\n'); }
        }
        line.push_str(&value.to_string());
        line.push('\n');
        if file.write_all(line.as_bytes()).is_err() {
            return false;
        }
        // Сбой сброса не является подтверждённой записью, даже если write_all завершился.
        sync(&file).is_ok()
    }
<<<<<<< HEAD
=======
}

    /// Переписать журнал целиком (подрезка). Через временное имя: половину файла не оставляем.
    fn replace(&self, body: &str) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..64 {
            let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
            let spare = self.path.with_extension(format!("jsonl.tmp-{}-{suffix}", std::process::id()));
            let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&spare) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            };
            let result = file.write_all(body.as_bytes()).and_then(|()| file.sync_data());
            drop(file);
            let result = result.and_then(|()| std::fs::rename(&spare, &self.path));
            if result.is_err() {
                let _ = std::fs::remove_file(&spare);
            }
            return result;
        }
        Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "не удалось занять временное имя журнала"))
    }
    value
}

fn parse_dismiss_target(value: &Value) -> Option<Intent> {
    let intent = parse_intent(value)?;
    // Повреждённая или неполная отметка не должна скрывать запись по значениям по умолчанию.
    (intent_value(&intent) == *value).then_some(intent)
}

fn parse_intent(value: &Value) -> Option<Intent> {
    Some(Intent {
        id: value["id"].as_u64()?,
        token: parse_token(value),
        op: value["op"].as_str().unwrap_or("?").to_string(),
        sources: value["sources"].as_array().map(|items| items.iter()
            .filter_map(|item| item.as_str()).map(PathBuf::from).collect()).unwrap_or_default(),
        destination: value["destination"].as_str().map(PathBuf::from),
        trash: value["trash"].as_bool().unwrap_or(false),
        at: value["at"].as_u64().unwrap_or(0),
        pid: value["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).unwrap_or(0),
    })
>>>>>>> d563ceb3b9dce1ca7384a4759d7b5f45597e259b
}

/// Один формат ссылки на намерение для записи и проверки отметки скрытия.
fn intent_value(intent: &Intent) -> Value {
    let mut value = json!({"id":intent.id, "op":intent.op,
        "sources":intent.sources.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "destination":intent.destination.as_ref().map(|p| p.display().to_string()),
        "trash":intent.trash, "at":intent.at, "pid":intent.pid});
    match &intent.token {
        Token::Legacy => {}
        Token::Tagged(token) => value["token"] = json!(token),
        Token::Invalid(token) => value["token"] = token.clone(),
    }
    value
}

fn parse_dismiss_target(value: &Value) -> Option<Intent> {
    let intent = parse_intent(value)?;
    // Повреждённая или неполная отметка не должна скрывать запись по значениям по умолчанию.
    (intent_value(&intent) == *value).then_some(intent)
}

fn parse_intent(value: &Value) -> Option<Intent> {
    Some(Intent {
        id: value["id"].as_u64()?,
        token: parse_token(value),
        op: value["op"].as_str().unwrap_or("?").to_string(),
        sources: value["sources"].as_array().map(|items| items.iter()
            .filter_map(|item| item.as_str()).map(PathBuf::from).collect()).unwrap_or_default(),
        destination: value["destination"].as_str().map(PathBuf::from),
        trash: value["trash"].as_bool().unwrap_or(false),
        at: value["at"].as_u64().unwrap_or(0),
        pid: value["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()).unwrap_or(0),
    })
}

/// Секунды от `UNIX_EPOCH`: одно представление времени на журнал и на отчёт.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-journal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог журнала");
        path
    }

    fn intent(id: u64, sources: Vec<PathBuf>) -> Intent {
        Intent {
            id,
            token: Token::Legacy,
            op: "copy".to_string(),
            sources,
            destination: None,
            trash: false,
            at: now(),
            pid: 1,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn journal_and_lock_symlinks_are_not_followed() {
        let dir = dir("nofollow");
        let victim = dir.join("victim");
        let path = dir.join(JOURNAL_NAME);
        let lock = path.with_extension("jsonl.lock");
        std::fs::write(&victim, b"foreign data").unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        let journal = Journal::at(path.clone());
        assert!(!journal.intent(&intent(1, Vec::new())));
        assert!(journal.read().is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"foreign data");
        std::fs::remove_file(&path).unwrap();
        // Убираем созданный первой попыткой lock и ставим вместо него ссылку.
        std::fs::remove_file(&lock).unwrap();
        std::os::unix::fs::symlink(&victim, &lock).unwrap();
        assert!(!journal.intent(&intent(2, Vec::new())));
        assert!(!path.exists());
        assert_eq!(std::fs::read(&victim).unwrap(), b"foreign data");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn journal_refuses_a_file_with_another_hard_link() {
        let dir = dir("hardlink");
        let victim = dir.join("victim");
        let path = dir.join(JOURNAL_NAME);
        std::fs::write(&victim, b"foreign data").unwrap();
        std::fs::hard_link(&victim, &path).unwrap();
        let journal = Journal::at(path);
        assert!(!journal.intent(&intent(1, Vec::new())));
        assert_eq!(std::fs::read(&victim).unwrap(), b"foreign data");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dismiss_append_refuses_when_opened_file_no_longer_matches_question() {
        let dir = dir("append-changed");
        let path = dir.join(JOURNAL_NAME);
        std::fs::write(&path, b"another journal\n").unwrap();
        let journal = Journal::at(path.clone());
        let written = journal.append_locked_with_sync(json!({"kind": "dismiss"}), |file| file.sync_data(), Some("shown\n"));
        assert!(!written);
        assert_eq!(std::fs::read(&path).unwrap(), b"another journal\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_sync_is_not_reported_as_a_durable_write() {
        let dir = dir("sync-error");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let written = journal.append_with_sync(json!({"kind": "intent", "id": 1}), |_| {
            Err(std::io::Error::other("сбой сброса"))
        });
        assert!(!written, "записанные, но не сброшенные байты не подтверждены");
        assert!(std::fs::read_to_string(journal.path()).expect("строка записана").contains("intent"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Намерение без итога — это и есть «прервано»; итог закрывает намерение.
    #[test]
    fn an_intent_without_a_result_is_what_gets_sorted_out() {
        let dir = dir("pending");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("a")])));
        assert!(journal.intent(&intent(2, vec![dir.join("b")])));
        assert!(journal.result(1, "done"));
        let open = journal.interrupted().expect("чтение журнала");
        assert_eq!(open.len(), 1, "закрытая операция не разбирается: {open:?}");
        assert_eq!(open[0].intent.id, 2);
        assert_eq!(open[0].intent.op, "copy");
        assert_eq!(dir.join("b"), open[0].intent.sources[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_result_does_not_close_a_later_intent_with_the_same_id() {
        let dir = dir("reused-id");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("old")])));
        assert!(journal.result(1, "done"));
        assert!(journal.intent(&intent(1, vec![dir.join("new")])));
        let open = journal.interrupted().expect("чтение журнала");
        assert_eq!(open.len(), 1, "новое намерение осталось без итога: {open:?}");
        assert_eq!(open[0].intent.sources, vec![dir.join("new")]);
        let history = journal.history().expect("чтение журнала");
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("new")] && entry.state.is_none()));
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("old")] && entry.state.as_deref() == Some("done")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn waiting_for_a_decision_is_not_a_completed_operation_after_restart() {
        let dir = dir("pending-result");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("source")])));
        assert!(journal.result(1, "pending"));
        assert_eq!(journal.interrupted().expect("чтение журнала").len(), 1, "ожидание не закрывает операцию");
        let history = journal.history().expect("чтение журнала");
        assert_eq!(history.len(), 1);
        assert!(history[0].interrupted());
        assert_eq!(history[0].state.as_deref(), Some("pending"));
        assert!(journal.result(1, "done"));
        assert!(journal.interrupted().expect("чтение журнала").is_empty(), "окончательный итог закрывает намерение");
        let history = journal.history().expect("чтение журнала");
        assert_eq!(history[0].state.as_deref(), Some("done"));
        assert!(!history[0].interrupted());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlapping_intents_with_the_same_id_are_not_guessed() {
        let dir = dir("ambiguous-id");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("first")])));
        assert!(journal.intent(&intent(1, vec![dir.join("second")])));
        assert!(journal.result(1, "done"));
        assert_eq!(journal.interrupted().expect("чтение журнала").len(), 2, "неизвестно, к какому намерению относится итог");
        assert!(journal.history().expect("чтение журнала").iter().all(|entry| entry.state.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repeated_legacy_id_keeps_the_later_outcome_unknown() {
        let dir = dir("legacy-late-result");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("old")])));
        assert!(journal.result(1, "done"));
        assert!(journal.intent(&intent(1, vec![dir.join("new")])));
        assert!(journal.result(1, "done")); // может относиться и к прежней операции
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].intent.sources, vec![dir.join("new")]);
        let history = journal.history().expect("история");
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("new")] && entry.interrupted()));
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("old")] && entry.state.as_deref() == Some("done")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn random_key_generation_refuses_entropy_failure() {
        assert!(Key::generate_with(|_| false).is_none());
        let key = Key::generate_with(|bytes| { bytes.fill(255); true }).expect("токен");
        assert_eq!(key.id, (1u64 << 53) - 1, "число точно представимо в JSON клиентах");
        assert_eq!(key.token(), "f".repeat(32));
        assert!(Key::generate().is_some(), "источник случайности доступен на испытанной ОС");
    }

    #[test]
    fn tagged_results_close_only_the_exact_key_even_when_ids_collide() {
        let dir = dir("tagged-collision");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let first_key = Key { id: 9, nonce: [1; 16] };
        let second_key = Key { id: 9, nonce: [2; 16] };
        let mut first = intent(9, vec![dir.join("first")]);
        first.token = Token::Tagged(first_key.token());
        let mut second = intent(9, vec![dir.join("second")]);
        second.token = Token::Tagged(second_key.token());
        let legacy = intent(9, vec![dir.join("legacy")]);
        assert!(journal.intent(&first));
        assert!(journal.intent(&second));
        assert!(journal.intent(&legacy));
        assert!(journal.result_key(first_key, "done"));
        assert!(journal.result_key(first_key, "done")); // поздний повтор не относится к другим
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.iter().map(|i| &i.intent).collect::<Vec<_>>(), vec![&second, &legacy]);
        assert!(journal.result(9, "failed"));
        assert_eq!(journal.interrupted().expect("журнал")[0].intent, second);
        assert!(journal.result_key(second_key, "done"));
        assert!(journal.interrupted().expect("журнал").is_empty());
        let history = journal.history().expect("история");
        assert!(history.iter().any(|e| e.sources == first.sources && e.state.as_deref() == Some("done")));
        assert!(history.iter().any(|e| e.sources == second.sources && e.state.as_deref() == Some("done")));
        assert!(history.iter().any(|e| e.sources == legacy.sources && e.state.as_deref() == Some("failed")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_late_repeated_result_cannot_close_a_later_operation_with_the_same_id() {
        let dir = dir("tagged-late-result");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let old_key = Key { id: 19, nonce: [5; 16] };
        let new_key = Key { id: 19, nonce: [6; 16] };
        let mut old = intent(19, vec![dir.join("old")]);
        old.token = Token::Tagged(old_key.token());
        let mut new = intent(19, vec![dir.join("new")]);
        new.token = Token::Tagged(new_key.token());
        assert!(journal.intent(&old));
        assert!(journal.result_key(old_key, "done"));
        assert!(journal.intent(&new));
        assert!(journal.result_key(old_key, "done"));
        assert!(journal.result(19, "done"));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].intent, new);
        let history = journal.history().expect("история");
        assert!(history.iter().any(|e| e.sources == new.sources && e.interrupted()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dismiss_targets_the_complete_tagged_identity() {
        let dir = dir("dismiss-tagged");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let key = Key { id: 20, nonce: [7; 16] };
        let mut item = intent(20, vec![dir.join("source")]);
        item.token = Token::Tagged(key.token());
        assert!(journal.intent(&item));
        let (visible, shown) = journal.dismiss_view().expect("снимок");
        assert_eq!(visible[0].intent, item);
        assert_eq!(journal.dismiss(&item, &shown), Ok(()));
        assert!(journal.interrupted().expect("журнал").is_empty());
        assert_eq!(journal.history().expect("история")[0].state.as_deref(), Some("dismissed"));
        assert!(journal.result_key(key, "done"));
        assert_eq!(journal.history().expect("история")[0].state.as_deref(), Some("done"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_or_malformed_results_do_not_close_a_tagged_intent() {
        let dir = dir("tagged-corrupt");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let key = Key { id: 10, nonce: [3; 16] };
        let mut tagged = intent(10, vec![dir.join("tagged")]);
        tagged.token = Token::Tagged(key.token());
        assert!(journal.intent(&tagged));
        assert!(journal.result(10, "done"));
        assert!(journal.append(json!({"kind":"result", "id":10, "token": null, "state":"done", "at":now()})));
        assert!(journal.append(json!({"kind":"result", "id":10, "token": key.token(), "at":now()})));
        assert!(journal.append(json!({"kind":"result", "id":10, "token": key.token(), "state":"dismissed", "at":now()})));
        assert_eq!(journal.interrupted().expect("журнал")[0].intent, tagged);
        assert!(journal.history().expect("история")[0].state.is_none());
        assert!(journal.result_key(key, "done"));
        assert!(journal.interrupted().expect("журнал").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_and_cleanup_results_do_not_prove_an_operation_finished() {
        let dir = dir("unknown-and-cleaned");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(98, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        assert!(journal.result(98, "cleaned"));
        assert_eq!(journal.interrupted().unwrap().len(), 1);
        assert!(journal.history().unwrap()[0].interrupted());
        assert!(journal.result(98, "not-a-real-outcome"));
        assert_eq!(journal.interrupted().unwrap().len(), 1);
        assert_eq!(journal.damaged_count().unwrap(), 1);
        assert!(journal.history().unwrap()[0].mark().contains("исход операции неизвестен"));
        assert!(journal.result(98, "done"));
        assert!(journal.interrupted().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn partial_result_stays_in_recovery_until_reviewed_or_completed() {
        let dir = dir("partial-recovery");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(101, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        assert!(journal.result(item.id, "partial"));
        assert_eq!(journal.interrupted().unwrap()[0].intent, item);
        assert_eq!(journal.history().unwrap()[0].state.as_deref(), Some("partial"));
        let (open, shown) = journal.dismiss_view().unwrap();
        journal.dismiss(&open[0].intent, &shown).unwrap();
        assert!(journal.interrupted().unwrap().is_empty());
        assert_eq!(journal.history().unwrap()[0].state.as_deref(), Some("dismissed"));
        assert!(journal.result(item.id, "done"));
        assert!(journal.interrupted().unwrap().is_empty());
        assert_eq!(journal.history().unwrap()[0].state.as_deref(), Some("done"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_journal_record_is_not_silently_treated_as_clean() {
        let dir = dir("unknown-kind");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(102, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        assert!(journal.append(json!({"kind":"future-record", "id":102})));
        assert_eq!(journal.damaged_count().unwrap(), 1);
        let (open, shown) = journal.dismiss_view().unwrap();
        assert_eq!(journal.dismiss(&open[0].intent, &shown), Err("recovery-journal-corrupt"));
        assert_eq!(journal.interrupted().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn malformed_intent_fields_are_visible_as_journal_damage() {
        let dir = dir("invalid-fields");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.append(json!({"kind":"intent", "id":1, "pid":4294967297u64, "destination":42})));
        assert_eq!(journal.damaged_count().unwrap(), 1);
        let (open, shown) = journal.dismiss_view().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].intent.pid, 0, "повреждённый PID не обрезается до другого процесса");
        assert_eq!(journal.dismiss(&open[0].intent, &shown), Err("recovery-journal-corrupt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_incomplete_legacy_result_is_not_treated_as_an_outcome() {
        let dir = dir("legacy-malformed-result");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(99, vec![dir.join("source")])));
        for value in [
            json!({"kind":"result", "id":99, "at":now()}),
            json!({"kind":"result", "id":99, "state":null, "at":now()}),
            json!({"kind":"result", "id":99, "state":"", "at":now()}),
        ] { assert!(journal.append(value)); }
        assert_eq!(journal.interrupted().expect("журнал").len(), 1);
        assert!(journal.history().expect("история")[0].interrupted());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn malformed_tagged_intent_remains_visible_and_cannot_match_a_result() {
        let dir = dir("tagged-invalid-intent");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.append(json!({"kind":"intent", "id":11, "token":null, "at":now(), "pid":1})));
        assert!(journal.result(11, "done"));
        assert!(journal.append(json!({"kind":"result", "id":11, "token":null, "state":"done", "at":now()})));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].intent.token, Token::Invalid(Value::Null));
        assert!(journal.history().expect("история")[0].interrupted());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_tagged_keys_are_not_guessed() {
        let dir = dir("tagged-duplicate-key");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let key = Key { id: 12, nonce: [4; 16] };
        let mut first = intent(12, vec![dir.join("first")]);
        first.token = Token::Tagged(key.token());
        let mut second = first.clone();
        second.sources = vec![dir.join("second")];
        assert!(journal.intent(&first));
        assert!(journal.intent(&second));
        assert!(journal.result_key(key, "done"));
        assert_eq!(journal.interrupted().expect("журнал").len(), 2);
        assert!(journal.history().expect("история").iter().all(HistoryEntry::interrupted));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dismiss_hides_only_the_report_and_retains_the_later_result() {
        let dir = dir("dismiss");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(71, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        assert_eq!(journal.dismiss(&item, &journal.read().expect("журнал")), Ok(()));
        assert!(journal.interrupted().expect("журнал").is_empty());
        let history = journal.history().expect("история");
        assert_eq!(history[0].mark(), "скрыто человеком; исход неизвестен");
        assert!(journal.result(71, "pending"));
        assert!(journal.interrupted().expect("журнал").is_empty());
        assert_eq!(journal.history().expect("история")[0].state.as_deref(), Some("dismissed"));
        assert!(journal.result(71, "done"));
        assert_eq!(journal.history().expect("история")[0].state.as_deref(), Some("done"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hidden_intents_still_prevent_ambiguous_results_from_closing_other_operations() {
        let dir = dir("dismiss-collision");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let first = intent(72, vec![dir.join("first")]);
        let second = intent(72, vec![dir.join("second")]);
        assert!(journal.intent(&first));
        assert!(journal.intent(&second));
        assert_eq!(journal.dismiss(&first, &journal.read().expect("журнал")), Ok(()));
        assert!(journal.result(72, "done"));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].intent, second, "чужое намерение не закрыто неоднозначным итогом");
        let history = journal.history().expect("история");
        assert!(history.iter().any(|entry| entry.sources == first.sources && entry.state.as_deref() == Some("dismissed")));
        assert!(history.iter().any(|entry| entry.sources == second.sources && entry.state.is_none()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dismiss_refuses_ambiguous_changed_current_or_locked_intents() {
        let dir = dir("dismiss-refusal");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(73, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        let guard = journal.try_write_lock().expect("замок");
        assert_eq!(journal.dismiss(&item, &journal.read().expect("журнал")), Err("recovery-journal-busy"));
        drop(guard);
        let mut current = intent(74, vec![dir.join("current")]);
        current.pid = std::process::id();
        assert!(journal.intent(&current));
        assert_eq!(journal.dismiss(&current, &journal.read().expect("журнал")), Err("recovery-current-process"));
        assert!(journal.intent(&item));
        assert_eq!(journal.dismiss(&item, &journal.read().expect("журнал")), Err("recovery-ambiguous"));
        let mut changed = item.clone();
        changed.sources = vec![dir.join("different")];
        assert_eq!(journal.dismiss(&changed, &journal.read().expect("журнал")), Err("recovery-changed"));
        assert_eq!(journal.interrupted().expect("журнал").len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_incomplete_dismiss_marker_does_not_hide_a_real_intent() {
        let dir = dir("dismiss-malformed");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let mut item = intent(76, vec![]);
        item.op = "?".to_string();
        assert!(journal.intent(&item));
        assert!(journal.append(json!({"kind":"dismiss", "at":now(), "target":{"id":76,"at":item.at,"pid":item.pid}})));
        assert_eq!(journal.interrupted().expect("журнал").len(), 1);
        assert!(journal.history().expect("история")[0].interrupted());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_result_between_question_and_dismiss_is_not_hidden_or_rewritten() {
        let dir = dir("dismiss-stale");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(75, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        let (_, shown) = journal.dismiss_view().expect("снимок");
        assert!(journal.result(75, "done"));
        assert_eq!(journal.dismiss(&item, &shown), Err("recovery-changed"));
        assert_eq!(journal.history().expect("история")[0].state.as_deref(), Some("done"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_identical_recreated_intent_does_not_replace_the_confirmed_one() {
        let dir = dir("dismiss-recreated");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let item = intent(77, vec![dir.join("source")]);
        assert!(journal.intent(&item));
        let (_, shown) = journal.dismiss_view().expect("снимок");
        assert!(journal.result(77, "done"));
        assert!(journal.intent(&item));
        assert_eq!(journal.dismiss(&item, &shown), Err("recovery-changed"));
        assert_eq!(journal.interrupted().expect("журнал").len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Битый хвост (падение посреди записи) не портит весь журнал.
    #[test]
    fn a_half_written_line_does_not_spoil_the_rest_of_the_journal() {
        let dir = dir("torn");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        assert!(journal.intent(&intent(7, vec![dir.join("a")])));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("журнал");
        file.write_all(b"{\"kind\":\"result\",\"id\":7,\"sta")
            .expect("обрывок");
        // Обрывок не закрывает намерение: значит, падение случилось до записи итога.
        let open = journal.interrupted().expect("чтение журнала");
        assert_eq!(open.len(), 1, "{open:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writing_after_a_torn_tail_keeps_the_new_operation_readable() {
        let dir = dir("append-after-torn");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        assert!(journal.intent(&intent(7, vec![dir.join("old")])));
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).expect("журнал");
        file.write_all(b"{\"kind\":\"result\",\"id\":7,\"sta").expect("обрывок");
        drop(file);
        assert!(journal.intent(&intent(8, vec![dir.join("new")])));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.iter().map(|item| item.intent.id).collect::<Vec<_>>(), vec![7, 8]);
        assert!(journal.result(8, "done"));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.iter().map(|item| item.intent.id).collect::<Vec<_>>(), vec![7]);
        let history = journal.history().expect("история");
        assert!(history.iter().any(|entry| entry.id == 8 && entry.state.as_deref() == Some("done")));
        assert!(history.iter().any(|entry| entry.id == 7 && entry.interrupted()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn writing_after_a_complete_line_without_newline_preserves_both_records() {
        let dir = dir("append-after-no-newline");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        assert!(journal.intent(&intent(1, vec![dir.join("first")])));
        let mut body = std::fs::read(&path).expect("журнал");
        assert_eq!(body.pop(), Some(b'\n'));
        std::fs::write(&path, body).expect("строка без перевода");
        assert!(journal.intent(&intent(2, vec![dir.join("second")])));
        let open = journal.interrupted().expect("журнал");
        assert_eq!(open.iter().map(|item| item.intent.id).collect::<Vec<_>>(), vec![1, 2]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Время само по себе не подтверждает исход операции.
    #[test]
    fn an_old_unresolved_intent_survives_age_and_trimming() {
        let dir = dir("old");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let mut old = intent(3, vec![dir.join("a")]);
        old.at = now().saturating_sub(JOURNAL_AGE + 60);
        assert!(journal.intent(&old));
        journal.trim();
        assert_eq!(journal.interrupted().expect("чтение журнала")[0].intent, old);
        assert!(journal.history().expect("история").iter().any(|entry| entry.id == old.id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_journal_keeps_open_and_hidden_intents_and_their_history() {
        let dir = dir("trim-open");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        let key = Key::generate().expect("случайность");
        let mut item = intent(key.id, vec![dir.join("source")]);
        item.token = Token::Tagged(key.token());
        assert!(journal.intent(&item));
        let shown = journal.read().unwrap();
        assert_eq!(journal.dismiss(&item, &shown), Ok(()));
        let second_key = Key::generate().expect("случайность");
        let mut visible = intent(second_key.id, vec![dir.join("visible")]);
        visible.token = Token::Tagged(second_key.token());
        assert!(journal.intent(&visible));
        let filler = format!("{{\"kind\":\"other\",\"at\":{},\"padding\":\"{}\"}}\n", now(), "x".repeat(JOURNAL_LIMIT as usize));
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(filler.as_bytes()).unwrap();
        drop(file);
        let before = std::fs::read(&path).unwrap();
        journal.trim();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(journal.has_hidden().unwrap());
        assert_eq!(journal.interrupted().unwrap()[0].intent, visible);
        assert!(journal.result_key(key, "done"));
        assert!(journal.history().unwrap().iter().any(|entry| entry.id == item.id && entry.state.as_deref() == Some("done")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trimming_keeps_legacy_correlation_history_and_damaged_lines() {
        let dir = dir("trim-legacy");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let first = intent(7, vec![dir.join("first")]);
        assert!(journal.intent(&first));
        assert!(journal.result(7, "done"));
        let mut file = std::fs::OpenOptions::new().append(true).open(journal.path()).unwrap();
        file.write_all(format!("{{\"at\":{},\"padding\":\"{}\"}}\n", now(), "x".repeat(JOURNAL_LIMIT as usize)).as_bytes()).unwrap();
        drop(file);
        journal.trim();
        assert!(journal.intent(&intent(7, vec![dir.join("later")])));
        assert!(journal.result(7, "done"));
        assert_eq!(journal.interrupted().unwrap().len(), 1, "поздний итог неоднозначен");
        let damaged_path = dir.join("damaged");
        let damaged = Journal::at(damaged_path.clone());
        std::fs::write(&damaged_path, "{broken\n").unwrap();
        damaged.trim();
        assert_eq!(std::fs::read_to_string(damaged_path).unwrap(), "{broken\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_active_writer_prevents_another_writer_and_trimming_from_replacing_its_journal() {
        let dir = dir("write-lock");
        let path = dir.join(JOURNAL_NAME);
        let first = Journal::at(path.clone());
        let second = Journal::at(path.clone());
        let body = format!("{{\"kind\":\"intent\",\"id\":1,\"op\":\"copy\",\"at\":{}}}\n", now());
        std::fs::write(&path, &body).expect("журнал");
        let guard = first.try_write_lock().expect("замок");
        assert!(!second.intent(&intent(2, vec![dir.join("source")])), "занятый замок — отказ записи");
        second.trim();
        assert_eq!(std::fs::read_to_string(&path).expect("журнал"), body);
        drop(guard);
        assert!(second.intent(&intent(2, vec![dir.join("source")])), "после освобождения запись возможна");
        assert_eq!(first.interrupted().expect("журнал").len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn trimming_does_not_follow_a_symlinked_journal_and_creates_no_files() {
        let dir = dir("trim-symlink");
        let path = dir.join(JOURNAL_NAME);
        let victim = dir.join("victim");
        let line = format!("{{\"kind\":\"result\",\"id\":1,\"state\":\"done\",\"at\":{}}}\n", now());
        let body = line.repeat(JOURNAL_LIMIT as usize / line.len() + 2);
        std::fs::write(&victim, &body).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        let journal = Journal::at(path.clone());
        journal.trim();
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), body);
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries.len(), 2, "нет даже временного файла или блокировки: {entries:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

<<<<<<< HEAD
    /// Подрезка убирает только старые завершённые строки: свежее и последнее остаётся,
    /// размер возвращается под предел.
    #[test]
    fn trimming_drops_old_finished_lines_and_keeps_the_newest() {
=======
    #[test]
    fn oversized_journal_keeps_open_and_hidden_intents_and_their_history() {
        let dir = dir("trim-open");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        let key = Key::generate().expect("случайность");
        let mut item = intent(key.id, vec![dir.join("source")]);
        item.token = Token::Tagged(key.token());
        assert!(journal.intent(&item));
        let shown = journal.read().unwrap();
        assert_eq!(journal.dismiss(&item, &shown), Ok(()));
        let second_key = Key::generate().expect("случайность");
        let mut visible = intent(second_key.id, vec![dir.join("visible")]);
        visible.token = Token::Tagged(second_key.token());
        assert!(journal.intent(&visible));
        let filler = format!("{{\"kind\":\"other\",\"at\":{},\"padding\":\"{}\"}}\n", now(), "x".repeat(JOURNAL_LIMIT as usize));
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(filler.as_bytes()).unwrap();
        drop(file);
        let before = std::fs::read(&path).unwrap();
        journal.trim();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(journal.has_hidden().unwrap());
        assert_eq!(journal.interrupted().unwrap()[0].intent, visible);
        assert!(journal.result_key(key, "done"));
        assert!(journal.history().unwrap().iter().any(|entry| entry.id == item.id && entry.state.as_deref() == Some("done")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trimming_keeps_legacy_correlation_history_and_damaged_lines() {
        let dir = dir("trim-legacy");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let first = intent(7, vec![dir.join("first")]);
        assert!(journal.intent(&first));
        assert!(journal.result(7, "done"));
        let mut file = std::fs::OpenOptions::new().append(true).open(journal.path()).unwrap();
        file.write_all(format!("{{\"at\":{},\"padding\":\"{}\"}}\n", now(), "x".repeat(JOURNAL_LIMIT as usize)).as_bytes()).unwrap();
        drop(file);
        journal.trim();
        assert!(journal.intent(&intent(7, vec![dir.join("later")])));
        assert!(journal.result(7, "done"));
        assert_eq!(journal.interrupted().unwrap().len(), 1, "поздний итог неоднозначен");
        let damaged_path = dir.join("damaged");
        let damaged = Journal::at(damaged_path.clone());
        std::fs::write(&damaged_path, "{broken\n").unwrap();
        damaged.trim();
        assert_eq!(std::fs::read_to_string(damaged_path).unwrap(), "{broken\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_active_writer_prevents_another_writer_and_trimming_from_replacing_its_journal() {
        let dir = dir("write-lock");
        let path = dir.join(JOURNAL_NAME);
        let first = Journal::at(path.clone());
        let second = Journal::at(path.clone());
        let body = format!("{{\"kind\":\"intent\",\"id\":1,\"op\":\"copy\",\"at\":{}}}\n", now());
        std::fs::write(&path, &body).expect("журнал");
        let guard = first.try_write_lock().expect("замок");
        assert!(!second.intent(&intent(2, vec![dir.join("source")])), "занятый замок — отказ записи");
        second.trim();
        assert_eq!(std::fs::read_to_string(&path).expect("журнал"), body);
        drop(guard);
        assert!(second.intent(&intent(2, vec![dir.join("source")])), "после освобождения запись возможна");
        assert_eq!(first.interrupted().expect("журнал").len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn disabled_trimming_does_not_replace_a_symlinked_journal_or_create_files() {
        let dir = dir("trim-symlink");
        let path = dir.join(JOURNAL_NAME);
        let victim = dir.join("victim");
        let line = format!("{{\"kind\":\"result\",\"id\":1,\"state\":\"done\",\"at\":{}}}\n", now());
        let body = line.repeat(JOURNAL_LIMIT as usize / line.len() + 2);
        std::fs::write(&victim, &body).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        let journal = Journal::at(path.clone());
        journal.trim();
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), body);
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries.len(), 2, "нет даже временного файла или блокировки: {entries:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Большой завершённый журнал остаётся целиком: автоматическая замена отключена.
    #[test]
    fn disabled_trimming_keeps_the_entire_large_journal() {
>>>>>>> d563ceb3b9dce1ca7384a4759d7b5f45597e259b
        let dir = dir("trim");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        // Больше предела: завершённые записи без старых ID и свежее завершённое намерение.
        let mut body = String::new();
        for id in 0..40_000 {
            body.push_str(&format!("{{\"kind\":\"result\",\"id\":{id},\"state\":\"done\",\"at\":{}}}\n", now()));
        }
        std::fs::write(&path, body).expect("журнал");
        assert!(std::fs::metadata(&path).expect("файл").len() > JOURNAL_LIMIT);
        let key = Key::generate().expect("случайность");
        let mut last = intent(key.id, vec![dir.join("last")]);
        last.token = Token::Tagged(key.token());
        assert!(journal.intent(&last));
        assert!(journal.result_key(key, "done"));
        assert!(journal.damaged_count().expect("чтение") == 0);
        journal.trim();
        let after = std::fs::metadata(&path).expect("файл").len();
        assert!(after <= JOURNAL_LIMIT, "журнал подрезан: {after}");
        let history = journal.history().expect("чтение журнала");
        assert!(history.iter().any(|entry| entry.id == key.id && entry.state.as_deref() == Some("done")), "свежая запись уцелела: {history:?}");
        // Ни одного временного имени после подрезки: замена идёт через временное и уходит.
        let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "временных имён не осталось: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Пока в журнале есть незавершённое намерение или неизвестная строка, подрезка не идёт:
    /// событие не теряется ради размера файла.
    #[test]
    fn trimming_is_refused_while_something_is_unresolved() {
        let dir = dir("trim-unresolved");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        let mut body = String::new();
        for id in 0..40_000 {
            body.push_str(&format!("{{\"kind\":\"result\",\"id\":{id},\"state\":\"done\",\"at\":{}}}\n", now()));
        }
        body.push_str(&format!(
            "{{\"kind\":\"intent\",\"id\":999999,\"op\":\"move\",\"sources\":[\"{}\"] ,\"token\":\"legacy\",\"at\":{}}}\n",
            dir.join("moved").display(), now()
        ));
        std::fs::write(&path, &body).expect("журнал");
        let before = std::fs::read(&path).expect("журнал до подрезки");
        assert!(before.len() as u64 > JOURNAL_LIMIT, "журнал больше предела");
        journal.trim();
        assert_eq!(std::fs::read(&path).expect("журнал после подрезки"), before, "незавершённое не тронуто");
        assert_eq!(journal.interrupted().expect("чтение").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
