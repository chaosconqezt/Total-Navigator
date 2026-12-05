//! История операций — **только для просмотра** (`FM-82`).
//!
//! Прежде чем что-то отменять, человек должен увидеть, что было. История — это ещё не действие:
//! она читает журнал `FM-62` и ничего на диске не меняет. Отмены здесь нет намеренно — она
//! появится в `FM-83` по одному проверенному сценарию.
//!
//! Незавершённые операции после сбоя идут сверху и отдельной группой: «вот что могло остаться»,
//! со ссылкой на пути. Это тот же журнал, что разбирает `recovery`; второго журнала нет.

use super::*;

impl Shell {
    pub(crate) fn history_entries(&self) -> std::io::Result<Vec<journal::HistoryEntry>> {
        self.journal.history()
    }

    /// Текст истории: незавершённое отдельной группой сверху, затем всё остальное.
    /// Ошибку чтения нельзя подменять пустой историей.
    pub fn history_text(&self) -> String {
        let entries = match self.history_entries() {
            Ok(entries) => entries,
            Err(error) => return self.journal_read_error(&error),
        };
        let warning = match self.journal_warnings() {
            Ok(warning) => warning,
            Err(error) => return self.journal_read_error(&error),
        };
        let mut lines = vec![format!("журнал: {}", self.journal.path().display())];
        if let Some(warning) = &warning {
            lines.push(warning.clone());
        }
        if entries.is_empty() {
            lines.push(
                if warning.is_some() {
                    "читаемых записей истории нет; полнота неизвестна"
                } else {
                    "история пуста: операций в журнале нет"
                }
                .to_string(),
            );
            lines.push("история ничего не меняет: это отчёт, а не отмена".to_string());
            return lines.join("\n");
        }
        let interrupted: Vec<&journal::HistoryEntry> =
            entries.iter().filter(|entry| entry.interrupted()).collect();
        if interrupted.is_empty() {
            if entries
                .iter()
                .any(|entry| entry.state.as_deref() == Some("dismissed"))
            {
                lines.push(
                    "нет видимых незавершённых записей; скрытые записи остаются ниже".to_string(),
                );
            } else if warning.is_some() {
                lines.push("видимых незавершённых записей нет; полнота неизвестна".to_string());
            } else {
                lines.push("незавершённых операций нет".to_string());
            }
        } else {
            lines.push(format!(
                "незавершённое или частичное — требует проверки ({}):",
                interrupted.len()
            ));
            for entry in &interrupted {
                lines.push(format!("  {}", describe(entry)));
                for path in &entry.sources {
                    lines.push(format!("    источник: {}", path.display()));
                }
                if let Some(destination) = &entry.destination {
                    lines.push(format!("    назначение: {}", destination.display()));
                }
            }
        }
        lines.push(String::new());
        lines.push(format!(
            "история ({} записей, свежее сверху):",
            entries.len()
        ));
        for entry in &entries {
            lines.push(format!("  {}", describe(entry)));
        }
        lines.push("история ничего не меняет: это отчёт, а не отмена".to_string());
        lines.join("\n")
    }
}

/// Одна запись одной строкой: операция, время и итог. Время — в общем формате (`timefmt`).
fn describe(entry: &journal::HistoryEntry) -> String {
    let at = timefmt::from_secs(entry.at as i64)
        .map(timefmt::format_time)
        .unwrap_or_else(|| "время неизвестно".to_string());
    let what = match (entry.op.as_str(), entry.trash) {
        ("delete", true) => "удаление в корзину".to_string(),
        ("delete", false) => "удаление окончательное".to_string(),
        (op, _) => op.to_string(),
    };
    let mut line = format!("{what} — {at} · {}", entry.mark());
    if line.len() > 200 {
        // Журнал — внешний ввод; 200-й байт может оказаться внутри UTF-8 символа.
        let mut end = 200;
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
    }
    line
}
