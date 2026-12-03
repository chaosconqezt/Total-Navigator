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

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Имя файла журнала в каталоге настроек.
pub(crate) const JOURNAL_NAME: &str = "operations.jsonl";
/// Предел размера: больше — журнал подрезается с начала.
pub(crate) const JOURNAL_LIMIT: u64 = 1024 * 1024;
/// Предел возраста в секундах: записи старше не разбираются.
pub(crate) const JOURNAL_AGE: u64 = 30 * 24 * 60 * 60;

/// Запись «собираюсь делать». Пишется **до** первого байта операции.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Intent {
    pub id: u64,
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
        let sources_left = self
            .intent
            .sources
            .iter()
            .filter(|source| source.exists())
            .count();
        let destination_exists = self
            .intent
            .destination
            .as_ref()
            .is_some_and(|destination| destination.exists());
        let parts = self
            .intent
            .destination
            .as_ref()
            .map(|destination| tn_fs::ops::leftover_parts(destination))
            .unwrap_or_default();
        Known {
            sources_total: self.intent.sources.len(),
            sources_left,
            destination_exists,
            parts,
        }
    }
}

/// Что видно по путям сейчас.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Known {
    pub sources_total: usize,
    /// Сколько источников ещё на месте: остальные уже уехали.
    pub sources_left: usize,
    pub destination_exists: bool,
    pub parts: Vec<PathBuf>,
}

/// Запись истории: одна операция, как её след в журнале (`FM-82`). `state` — то слово, которое
/// записал итог (`done`, `failed`, `cleaned`, …); `None` — итога нет, то есть операция прервана.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryEntry {
    pub id: u64,
    pub op: String,
    pub sources: Vec<PathBuf>,
    pub destination: Option<PathBuf>,
    pub trash: bool,
    pub at: u64,
    pub state: Option<String>,
}

impl HistoryEntry {
    /// Итог словом — одним для журнала, отчёта и протокола. Незавершённое называется
    /// «итог не записан», а не «в работе»: операции этой уже нет.
    pub(crate) fn mark(&self) -> &'static str {
        match self.state.as_deref() {
            None => "итог не записан",
            Some("done") => "сделано",
            Some("failed") => "остановлено",
            Some("cleaned") => "остатки убраны",
            Some("canceled") => "отменено",
            Some("partial") => "частично",
            Some("pending") => "ждёт решения",
            Some(_) => "итог записан",
        }
    }

    /// Прервана ли операция: намерение есть, итога нет.
    pub(crate) fn interrupted(&self) -> bool {
        self.state.is_none()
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

    /// Записать намерение. `false` — записать не удалось; операция из-за этого не отменяется:
    /// отсутствие журнала не должно мешать человеку работать.
    pub(crate) fn intent(&self, intent: &Intent) -> bool {
        self.append(json!({
            "kind": "intent",
            "id": intent.id,
            "op": intent.op,
            "sources": intent.sources.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "destination": intent.destination.as_ref().map(|path| path.display().to_string()),
            "trash": intent.trash,
            "at": intent.at,
            "pid": intent.pid,
        }))
    }

    /// Записать итог: операция закончилась (успехом, отказом или отменой — это видно по `state`).
    pub(crate) fn result(&self, id: u64, state: &str) -> bool {
        self.append(json!({"kind": "result", "id": id, "state": state, "at": now()}))
    }

    /// Записи «начал и не закончил» — то, что разбирается при старте.
    pub(crate) fn interrupted(&self) -> Vec<Interrupted> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let mut open: Vec<Intent> = Vec::new();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                // Битый хвост — это как раз то, что оставляет падение посреди записи. Молча
                // выбрасываем: остальные строки читаются дальше, и журнал не «портится целиком».
                continue;
            };
            match value["kind"].as_str() {
                Some("intent") => {
                    let Some(id) = value["id"].as_u64() else {
                        continue;
                    };
                    let at = value["at"].as_u64().unwrap_or(0);
                    if now().saturating_sub(at) > JOURNAL_AGE {
                        // Старое не разбираем: то, что случилось месяц назад, уже не «авария».
                        continue;
                    }
                    let sources = value["sources"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| item.as_str())
                                .map(PathBuf::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    open.push(Intent {
                        id,
                        op: value["op"].as_str().unwrap_or("?").to_string(),
                        sources,
                        destination: value["destination"].as_str().map(PathBuf::from),
                        trash: value["trash"].as_bool().unwrap_or(false),
                        at,
                        pid: value["pid"].as_u64().unwrap_or(0) as u32,
                    });
                }
                Some("result") => {
                    if let Some(id) = value["id"].as_u64() {
                        // ID повторяются после перезапуска. Итог закрывает только ранее открытое
                        // намерение; если одновременно открыто несколько с тем же ID, нельзя
                        // угадать, к какому он относится, — оставляем оба на разбор.
                        let candidates: Vec<usize> = open.iter().enumerate()
                            .filter_map(|(index, intent)| (intent.id == id).then_some(index))
                            .collect();
                        if candidates.len() == 1 {
                            open.remove(candidates[0]);
                        }
                    }
                }
                _ => {}
            }
        }
        open.into_iter().map(|intent| Interrupted { intent }).collect()
    }

    /// История операций — **только чтение** (`FM-82`): ни одной записи, ни одного изменения на диске.
    /// Свежее сверху; старые записи и битые строки отбрасываются так же, как при разборе аварии.
    pub(crate) fn history(&self) -> Vec<HistoryEntry> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let mut entries: Vec<HistoryEntry> = Vec::new();
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(id) = value["id"].as_u64() else {
                continue;
            };
            match value["kind"].as_str() {
                Some("intent") => {
                    let age = now().saturating_sub(value["at"].as_u64().unwrap_or(0));
                    if age > JOURNAL_AGE {
                        continue;
                    }
                    entries.push(HistoryEntry {
                        id,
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
                        state: None,
                    });
                }
                Some("result") => {
                    let candidates: Vec<usize> = entries.iter().enumerate()
                        .filter_map(|(index, entry)| {
                            (entry.id == id && entry.state.is_none()).then_some(index)
                        })
                        .collect();
                    if candidates.len() == 1 {
                        entries[candidates[0]].state =
                            value["state"].as_str().map(|state| state.to_string());
                    }
                }
                _ => {}
            }
        }
        entries.reverse();
        entries.truncate(HISTORY_SHOWN);
        entries
    }

    /// Подрезать журнал: по размеру (с начала) и по возрасту. Зовётся при старте.
    pub(crate) fn trim(&self) {
        let Ok(metadata) = std::fs::metadata(&self.path) else {
            return;
        };
        let limit = now().saturating_sub(JOURNAL_AGE);
        let too_big = metadata.len() > JOURNAL_LIMIT;
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return;
        };
        let mut kept: Vec<String> = Vec::new();
        for line in text.lines() {
            let fresh = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|value| value["at"].as_u64())
                .map(|at| at >= limit)
                .unwrap_or(false);
            if fresh {
                kept.push(line.to_string());
            }
        }
        if !too_big && kept.len() == text.lines().count() {
            return;
        }
        // По размеру режем с начала: свежее — в конце файла.
        while kept.len() > 1
            && kept.iter().map(|line| line.len() + 1).sum::<usize>() as u64 > JOURNAL_LIMIT
        {
            kept.remove(0);
        }
        let mut body = kept.join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        let _ = self.replace(&body);
    }

    /// Дописать строку и сбросить её на диск.
    fn append(&self, value: Value) -> bool {
        if !self.writable {
            return false;
        }
        // Каталог журнала создаётся при первой записи: `open` не должен ничего менять на диске.
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return false;
        };
        let mut line = value.to_string();
        line.push('\n');
        if file.write_all(line.as_bytes()).is_err() {
            return false;
        }
        // `sync_data`, а не `sync_all`: содержимое важнее метаданных, а платить дважды незачем.
        let _ = file.sync_data();
        true
    }

    /// Переписать журнал целиком (подрезка). Через временное имя: половину файла не оставляем.
    fn replace(&self, body: &str) -> std::io::Result<()> {
        let spare = self.path.with_extension("jsonl.tmp");
        std::fs::write(&spare, body)?;
        std::fs::rename(&spare, &self.path)
    }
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
            op: "copy".to_string(),
            sources,
            destination: None,
            trash: false,
            at: now(),
            pid: 1,
        }
    }

    /// Намерение без итога — это и есть «прервано»; итог закрывает намерение.
    #[test]
    fn an_intent_without_a_result_is_what_gets_sorted_out() {
        let dir = dir("pending");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("a")])));
        assert!(journal.intent(&intent(2, vec![dir.join("b")])));
        assert!(journal.result(1, "done"));
        let open = journal.interrupted();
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
        let open = journal.interrupted();
        assert_eq!(open.len(), 1, "новое намерение осталось без итога: {open:?}");
        assert_eq!(open[0].intent.sources, vec![dir.join("new")]);
        let history = journal.history();
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("new")] && entry.state.is_none()));
        assert!(history.iter().any(|entry| entry.sources == vec![dir.join("old")] && entry.state.as_deref() == Some("done")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlapping_intents_with_the_same_id_are_not_guessed() {
        let dir = dir("ambiguous-id");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        assert!(journal.intent(&intent(1, vec![dir.join("first")])));
        assert!(journal.intent(&intent(1, vec![dir.join("second")])));
        assert!(journal.result(1, "done"));
        assert_eq!(journal.interrupted().len(), 2, "неизвестно, к какому намерению относится итог");
        assert!(journal.history().iter().all(|entry| entry.state.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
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
        let open = journal.interrupted();
        assert_eq!(open.len(), 1, "{open:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Старые намерения не разбираются: месяц спустя это уже не авария.
    #[test]
    fn an_intent_older_than_the_limit_is_not_offered_for_sorting_out() {
        let dir = dir("old");
        let journal = Journal::at(dir.join(JOURNAL_NAME));
        let mut old = intent(3, vec![dir.join("a")]);
        old.at = now().saturating_sub(JOURNAL_AGE + 60);
        assert!(journal.intent(&old));
        assert!(journal.interrupted().is_empty(), "старое не разбираем");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Подрезка по размеру убирает старое с начала и оставляет свежее.
    #[test]
    fn trimming_keeps_the_newest_lines() {
        let dir = dir("trim");
        let path = dir.join(JOURNAL_NAME);
        let journal = Journal::at(path.clone());
        // Больше предела: много старых намерений и одно свежее.
        let mut body = String::new();
        for id in 0..40_000 {
            body.push_str(&format!("{{\"kind\":\"result\",\"id\":{id},\"at\":{}}}\n", now()));
        }
        std::fs::write(&path, body).expect("журнал");
        assert!(std::fs::metadata(&path).expect("файл").len() > JOURNAL_LIMIT);
        assert!(journal.intent(&intent(9999, vec![dir.join("last")])));
        journal.trim();
        assert!(
            std::fs::metadata(&path).expect("файл").len() <= JOURNAL_LIMIT,
            "журнал подрезан"
        );
        let open = journal.interrupted();
        assert_eq!(open.len(), 1, "свежее намерение уцелело: {open:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
