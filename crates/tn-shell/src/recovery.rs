//! Восстановление после аварийного завершения (`FM-62`): журнал на диске, отчёт и явные действия.
//!
//! Автоматического откатa нет и не будет. Журнал отвечает на вопрос «что успело начаться до
//! падения», а что с этим делать — решает человек: проверить, убрать временные файлы, восстановить
//! то, что вернуть безопасно. Обещаний отмены после перезапуска здесь не появляется.

use std::path::PathBuf;

use super::*;

impl Shell {
    /// Записать намерение перед долгой операцией и запомнить номер записи. `None` — журнал
    /// недоступен: работа идёт, но записи нет, и это не повод отказывать человеку.
    pub(crate) fn journal_intent(
        &mut self,
        op: &str,
        sources: &[PathBuf],
        destination: Option<&Path>,
        trash: bool,
    ) -> u64 {
        self.journal_seq += 1;
        let id = self.journal_seq;
        self.journal.intent(&journal::Intent {
            id,
            op: op.to_string(),
            sources: sources.to_vec(),
            destination: destination.map(Path::to_path_buf),
            trash,
            at: journal::now(),
            pid: std::process::id(),
        });
        id
    }

    /// Закрыть запись журнала итогом: операция закончилась (успехом, отказом или отменой).
    pub(crate) fn journal_result(&mut self, id: u64, state: &str) {
        self.journal.result(id, state);
    }

    /// Разбор при старте: намерения без итога и то, что видно по путям сейчас.
    pub(crate) fn recovery_items(&self) -> Vec<(journal::Interrupted, journal::Known)> {
        self.journal
            .interrupted()
            .into_iter()
            .map(|item| {
                let known = item.known();
                (item, known)
            })
            .collect()
    }

    /// Текст отчёта: что прервалось, когда и что известно. Никаких догадок — «неизвестно» так и
    /// называется.
    pub fn recovery_text(&self) -> String {
        let items = self.recovery_items();
        if items.is_empty() {
            return "незавершённых операций нет".to_string();
        }
        let mut lines = Vec::new();
        lines.push(format!("журнал: {}", self.journal.path().display()));
        for (index, (item, known)) in items.iter().enumerate() {
            let intent = &item.intent;
            lines.push(format!(
                "{}. {} — {} · {}",
                index + 1,
                intent.op,
                timefmt::from_secs(intent.at as i64)
                    .map(timefmt::format_time)
                    .unwrap_or_else(|| "время неизвестно".to_string()),
                "начата"
            ));
            lines.push(format!(
                "   пути: источников {} — на месте {}, назначение {}",
                known.sources_total,
                known.sources_left,
                if known.destination_exists {
                    "есть"
                } else {
                    "нет или неизвестно"
                }
            ));
            if !known.parts.is_empty() {
                lines.push(format!(
                    "   временные файлы: {} (первый — {})",
                    known.parts.len(),
                    known.parts[0].display()
                ));
            }
        }
        lines.push(
            "вернуть нельзя автоматически: журнал — отчёт, а не обещание отмены; решения — за вами"
                .to_string(),
        );
        lines.join("\n")
    }

    /// «Убрать временные файлы»: сначала вопрос со списком, потом удаление. Молча не удаляется
    /// ничего — это правило `FS-SAFETY.md` §1.5.
    pub fn recovery_clean(&mut self) -> Outcome {
        let parts: Vec<PathBuf> = self
            .recovery_items()
            .into_iter()
            .flat_map(|(_, known)| known.parts)
            .collect();
        if parts.is_empty() {
            return Outcome::Error("recovery-nothing-to-clean".to_string());
        }
        let names: Vec<String> = parts.iter().map(|path| path.display().to_string()).collect();
        self.recovery_pending_parts = parts;
        self.dialog_open(Dialog::confirm(ConfirmAction::RecoveryClean, &names))
    }

    /// Ответ «да» на вопрос об остатках: удаление окончательное, поэтому список был показан заранее.
    pub(crate) fn recovery_clean_now(&mut self) -> Outcome {
        let parts = std::mem::take(&mut self.recovery_pending_parts);
        if parts.is_empty() {
            return Outcome::Error("recovery-nothing-to-clean".to_string());
        }
        let cancel = CancelToken::new();
        let mut removed = 0usize;
        for part in &parts {
            if tn_fs::ops::remove(std::slice::from_ref(part), DeleteMode::Permanent, &cancel).is_ok() {
                removed += 1;
            }
        }
        // Записи, у которых остатков больше нет, закрываются итогом: разбирать нечего.
        for item in self.journal.interrupted() {
            if item
                .known()
                .parts
                .iter()
                .all(|part| !part.exists() && parts.contains(part))
            {
                self.journal.result(item.intent.id, "cleaned");
            }
        }
        // Итог называет число: «убрано» без числа — догадка, а не отчёт. Место итога то же, что у
        // `clean-parts`: `last_op` в `state` и строка статуса.
        self.last_op = Some(LastOp {
            kind: "recovery-clean",
            report: OpReport {
                files: removed,
                ..OpReport::default()
            },
        });
        self.refresh_both();
        if removed == 0 {
            Outcome::Error("recovery-nothing-cleaned".to_string())
        } else {
            Outcome::Done
        }
    }

    /// «Восстановить, где безопасно»: после отказа от файловой отмены (заход 77) возвращать нечего —
    /// содержимое файлов журнал не хранит. Честный отказ лучше воскрешения недописанного файла.
    pub fn recovery_restore(&mut self) -> Outcome {
        let items = self.recovery_items();
        if items.is_empty() {
            return Outcome::Error("recovery-nothing-to-restore".to_string());
        }
        let what: Vec<String> = items
            .iter()
            .map(|(item, _)| item.intent.op.clone())
            .collect();
        Outcome::Error(format!(
            "restore-impossible: вернуть нельзя ({}) — журнал хранит пути и время, но не содержимое; \
             отмена файловых операций выпилена (FM-76), восстановление — дело человека",
            what.join(", ")
        ))
    }

    /// Блок `state.recovery`: `null`, когда разбирать нечего (вилка C — не показываем пустой блок).
    pub(crate) fn recovery_json(&self) -> serde_json::Value {
        let items = self.recovery_items();
        if items.is_empty() {
            return serde_json::Value::Null;
        }
        let ops: Vec<serde_json::Value> = items
            .iter()
            .map(|(item, known)| {
                serde_json::json!({
                    "op": item.intent.op,
                    "at": item.intent.at,
                    "pid": item.intent.pid,
                    "trash": item.intent.trash,
                    "sources": known.sources_total,
                    "sources_left": known.sources_left,
                    "destination": item.intent.destination.as_ref().map(|path| path.display().to_string()),
                    "destination_exists": known.destination_exists,
                    "parts": known.parts.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::json!({ "count": ops.len(), "ops": ops })
    }

    /// Записать итог по номеру задачи: журнал закрывает намерение, когда работа закончилась.
    pub(crate) fn close_journal_of_job(&mut self, job: u64, state: &str) {
        if let Some(id) = self.journal_of_job.remove(&job) {
            self.journal.result(id, state);
        }
    }

    /// Запомнить связь «задача очереди → запись журнала».
    pub(crate) fn link_journal(&mut self, job: u64, id: u64) {
        self.journal_of_job.insert(job, id);
    }
}
