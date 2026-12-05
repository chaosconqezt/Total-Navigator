//! Восстановление после аварийного завершения (`FM-62`): журнал на диске, отчёт и явные действия.
//!
//! Автоматического откатa нет и не будет. Журнал отвечает на вопрос «что успело начаться до
//! падения», а что с этим делать — требуется явный выбор: проверить, убрать временные файлы, восстановить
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
    ) -> Option<journal::Key> {
        let Some(key) = journal::Key::generate() else {
            self.warn_journal_write();
            return None;
        };
        let written = self.journal.intent(&journal::Intent {
            id: key.id,
            token: journal::Token::Tagged(key.token()),
            op: op.to_string(),
            sources: sources.to_vec(),
            destination: destination.map(Path::to_path_buf),
            trash,
            at: journal::now(),
            pid: std::process::id(),
        });
        if written {
            Some(key)
        } else {
            self.warn_journal_write();
            None
        }
    }

    fn warn_journal_write(&mut self) {
        if self.journal.enabled() {
            self.journal_warning = Some(format!(
                "запись или сброс журнала {} не удались; сведения об операциях могут быть неполными",
                self.journal.path().display()
            ));
        }
    }

    /// Закрыть только записанное намерение: чужой старый ID нельзя закрывать после сбоя записи.
    pub(crate) fn journal_result(&mut self, id: Option<journal::Key>, state: &str) {
        if let Some(id) = id
            && !self.journal.result_key(id, state)
        {
            self.warn_journal_write();
        }
    }

    /// Разбор при старте: намерения без итога и то, что видно по путям сейчас.
    pub(crate) fn recovery_items(
        &self,
    ) -> std::io::Result<Vec<(journal::Interrupted, journal::Known)>> {
        Ok(self
            .journal
            .interrupted()?
            .into_iter()
            .map(|item| {
                let known = item.known();
                (item, known)
            })
            .collect())
    }

    pub(crate) fn journal_read_error(&self, error: &std::io::Error) -> String {
        format!(
            "не удалось прочитать журнал {}: {error}; состояние операций неизвестно",
            self.journal.path().display()
        )
    }

    /// Предупреждения о текущем сбое записи и о неразобранных строках журнала.
    pub(crate) fn journal_warnings(&self) -> std::io::Result<Option<String>> {
        let damaged = self.journal.damaged_count()?;
        let mut warnings = Vec::new();
        if let Some(warning) = &self.journal_warning {
            warnings.push(warning.clone());
        }
        if damaged > 0 {
            warnings.push(format!("повреждённых строк журнала: {damaged}; история и состояние операций могут быть неполными"));
        }
        Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
    }

    /// Текст отчёта: что прервалось, когда и что известно. Никаких догадок — «неизвестно» так и
    /// называется.
    pub fn recovery_text(&self) -> String {
        let items = match self.recovery_items() {
            Ok(items) => items,
            Err(error) => return self.journal_read_error(&error),
        };
        let warning = match self.journal_warnings() {
            Ok(warning) => warning,
            Err(error) => return self.journal_read_error(&error),
        };
        if items.is_empty() {
            if let Some(warning) = warning {
                return warning;
            }
            return match self.journal.has_hidden() {
                Ok(true) => {
                    "нет видимых записей для разбора; скрытые записи остаются в истории".to_string()
                }
                Ok(false) => "незавершённых операций нет".to_string(),
                Err(error) => self.journal_read_error(&error),
            };
        }
        let mut lines = Vec::new();
        lines.push(format!("журнал: {}", self.journal.path().display()));
        if let Some(warning) = warning {
            lines.push(warning);
        }
        for (index, (item, known)) in items.iter().enumerate() {
            let intent = &item.intent;
            lines.push(format!(
                "{}. {} — {} · {}",
                index + 1,
                intent.op,
                timefmt::from_secs(intent.at as i64)
                    .map(timefmt::format_time)
                    .unwrap_or_else(|| "время неизвестно".to_string()),
                "требует проверки; подробный итог в журнале не хранится"
            ));
            lines.push(format!(
                "   id {} pid {} at {}",
                intent.id, intent.pid, intent.at
            ));
            lines.push(format!(
                "   пути: источников {} — имён на месте {}, неизвестно {}, назначение {} (идентичность не проверена)",
                known.sources_total,
                known.sources_left,
                known.sources_unknown,
                if known.destination_exists {
                    "есть"
                } else if known.destination_unknown {
                    "неизвестно"
                } else {
                    "нет или не указано"
                }
            ));
            for source in &intent.sources {
                lines.push(format!("   источник: {}", source.display()));
            }
            if let Some(destination) = &intent.destination {
                lines.push(format!("   назначение: {}", destination.display()));
            }
            if intent.op == "split" || intent.op == "join" {
                lines.push("   проверьте части с числовыми расширениями и собранный файл вручную; их принадлежность не доказана".to_string());
            }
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
        if self.dialog.is_some() {
            return Outcome::Error("dialog-already-open".to_string());
        }
        let items = match self.recovery_items() {
            Ok(items) => items,
            Err(error) => return Outcome::Error(self.journal_read_error(&error)),
        };
        let mut parts: Vec<PathBuf> = items
            .into_iter()
            .flat_map(|(_, known)| known.parts)
            .collect();
        parts.sort();
        parts.dedup();
        if parts.is_empty() {
            match self.journal_warnings() {
                Ok(Some(warning)) => return Outcome::Error(warning),
                Err(error) => return Outcome::Error(self.journal_read_error(&error)),
                Ok(None) => {}
            }
            return Outcome::Error("recovery-nothing-to-clean".to_string());
        }
        self.ask_clean_parts(parts, "recovery-nothing-to-clean")
    }

    /// Общий вопрос для остатка панели и восстановления; префикс не удостоверяет владение.
    pub(crate) fn ask_clean_parts(
        &mut self,
        parts: Vec<PathBuf>,
        empty_error: &'static str,
    ) -> Outcome {
        if self.dialog.is_some() {
            return Outcome::Error("dialog-already-open".to_string());
        }
        if parts.is_empty() {
            return Outcome::Error(empty_error.to_string());
        }
        // Диалог без проверенной прокрутки: не подтверждаем длинный список, который может не
        // поместиться на экране. Кандидаты можно разобрать вручную по одному.
        if parts.len() > 5 {
            return Outcome::Error(
                "too-many-parts: больше пяти кандидатов; проверьте и удалите нужные вручную"
                    .to_string(),
            );
        }
        let mut confirmed = Vec::with_capacity(parts.len());
        for path in &parts {
            let shot = match tn_fs::ops::snapshot(path) {
                Ok(shot) if !shot.is_dir && !shot.is_symlink => shot,
                Ok(_) => return Outcome::Error(format!("recovery-not-a-file: {}", path.display())),
                Err(error) => return Outcome::Error(error.wire()),
            };
            if let Err(error) = tn_fs::ops::regular_file(path) {
                return Outcome::Error(error.wire());
            }
            confirmed.push(tn_fs::Confirmed {
                path: path.clone(),
                shot,
                tree: None,
            });
        }
        let names: Vec<String> = parts.iter().map(|path| format!("{path:?}")).collect();
        let outcome = self.dialog_open(Dialog::confirm(ConfirmAction::RecoveryClean, &names));
        if self.dialog.is_some() {
            self.recovery_pending_parts = confirmed;
        }
        outcome
    }

    /// Ответ «да» на вопрос об остатках: удаление окончательное, поэтому список был показан заранее.
    pub(crate) fn recovery_clean_now(&mut self) -> Outcome {
        let parts = std::mem::take(&mut self.recovery_pending_parts);
        if parts.is_empty() {
            return Outcome::Error("recovery-nothing-to-clean".to_string());
        }
        // Уборка не доказывает, что прерванная операция завершилась: её запись в журнале остаётся.
        // Само удаление сверяет снимки из вопроса и сохраняет частичный отчёт при ошибке.
        self.finish_planned("recovery-clean", parts.len(), |cancel| {
            tn_fs::ops::remove_exact(&parts, DeleteMode::Permanent, cancel)
        })
    }

    /// Явно скрыть одно намерение по трём показанным числам, затем спросить человека.
    /// Это действие не доказывает, что другой процесс уже завершился.
    pub fn recovery_dismiss(&mut self, id: u64, pid: u32, at: u64) -> Outcome {
        if self.dialog.is_some() {
            return Outcome::Error("dialog-already-open".to_string());
        }
        let (items, shown) = match self.journal.dismiss_view() {
            Ok(view) => view,
            Err(error) => return Outcome::Error(self.journal_read_error(&error)),
        };
        let matches: Vec<_> = items
            .into_iter()
            .filter(|item| item.intent.id == id && item.intent.pid == pid && item.intent.at == at)
            .collect();
        let item = match matches.as_slice() {
            [one] => &one.intent,
            [] => return Outcome::Error("recovery-not-found".to_string()),
            _ => return Outcome::Error("recovery-ambiguous".to_string()),
        };
        if item.pid == std::process::id() {
            return Outcome::Error("recovery-current-process".to_string());
        }
        let mut details = vec![format!(
            "{} · id {} pid {} at {}",
            item.op, item.id, item.pid, item.at
        )];
        details.extend(
            item.sources
                .iter()
                .map(|p| format!("источник: {}", p.display())),
        );
        if let Some(path) = &item.destination {
            details.push(format!("назначение: {}", path.display()));
        }
        self.recovery_pending_dismiss = Some((item.clone(), shown));
        self.dialog_open(Dialog::confirm(ConfirmAction::RecoveryDismiss, &details))
    }

    pub(crate) fn recovery_dismiss_now(&mut self) -> Outcome {
        let Some((item, shown)) = self.recovery_pending_dismiss.take() else {
            return Outcome::Error("recovery-no-dismiss-selection".to_string());
        };
        match self.journal.dismiss(&item, &shown) {
            Ok(()) => Outcome::Done,
            Err(error) => {
                if error == "recovery-journal-write-failed" {
                    self.warn_journal_write();
                }
                Outcome::Error(error.to_string())
            }
        }
    }

    /// «Восстановить, где безопасно»: после отказа от файловой отмены (заход 77) возвращать нечего —
    /// содержимое файлов журнал не хранит. Честный отказ лучше воскрешения недописанного файла.
    pub fn recovery_restore(&mut self) -> Outcome {
        let items = match self.recovery_items() {
            Ok(items) => items,
            Err(error) => return Outcome::Error(self.journal_read_error(&error)),
        };
        if items.is_empty() {
            match self.journal_warnings() {
                Ok(Some(warning)) => return Outcome::Error(warning),
                Err(error) => return Outcome::Error(self.journal_read_error(&error)),
                Ok(None) => {}
            }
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
        let items = match self.recovery_items() {
            Ok(items) => items,
            Err(error) => {
                return serde_json::json!({
                    "count": null, "ops": [], "error": self.journal_read_error(&error),
                    "warning": self.journal_warning.as_ref(),
                });
            }
        };
        let warning = match self.journal_warnings() {
            Ok(warning) => warning,
            Err(error) => {
                return serde_json::json!({
                    "count": null, "ops": [], "error": self.journal_read_error(&error),
                    "warning": self.journal_warning.as_ref(),
                });
            }
        };
        if items.is_empty() && warning.is_none() {
            return serde_json::Value::Null;
        }
        let ops: Vec<serde_json::Value> = items
            .iter()
            .map(|(item, known)| {
                serde_json::json!({
                    "op": item.intent.op,
                    "id": item.intent.id,
                    "at": item.intent.at,
                    "pid": item.intent.pid,
                    "trash": item.intent.trash,
                    "sources": known.sources_total,
                    "sources_left": known.sources_left,
                    "sources_unknown": known.sources_unknown,
                    "destination_unknown": known.destination_unknown,
                    "destination": item.intent.destination.as_ref().map(|path| path.display().to_string()),
                    "destination_exists": known.destination_exists,
                    "parts": known.parts.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                })
            })
            .collect();
        if let Some(warning) = warning {
            serde_json::json!({ "count": ops.len(), "ops": ops, "warning": warning })
        } else {
            serde_json::json!({ "count": ops.len(), "ops": ops })
        }
    }

    /// Записать итог по номеру задачи: журнал закрывает намерение, когда работа закончилась.
    pub(crate) fn close_journal_of_job(&mut self, job: u64, state: &str) {
        if let Some(id) = self.journal_of_job.remove(&job) {
            self.journal_result(Some(id), state);
        }
    }

    /// Запомнить связь только при подтверждённой записи намерения.
    pub(crate) fn link_journal(&mut self, job: u64, id: Option<journal::Key>) {
        if let Some(id) = id {
            self.journal_of_job.insert(job, id);
        }
    }
}
