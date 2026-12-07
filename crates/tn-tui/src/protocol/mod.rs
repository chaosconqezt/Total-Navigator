//! Двери протокола `tn-tui`: одна строка stdin — один ответ.
//! Разделено по семьям, как `docs/HEADLESS.md` §3: экран, панели, ввод, операции, окна текста,
//! диалоги. Цикл (`main.rs`) держит только stdin/stdout и точку `.` — раньше это была одна функция
//! `main` на 1098 строк, где ветки протокола соседствовали с разбором `--left`. Каждая семья отдаёт
//! `None` на чужую команду: имена не пересекаются, порядок ничего не значит.

mod dialogs;
mod input;
mod ops;
mod panes;
mod screen;
mod text;

use std::io::Write;
use std::path::{Path, PathBuf};

use tn_core::command::Command;
use tn_core::sort::SortKey;
use tn_shell::{ConflictPolicy, DeleteMode, Outcome, Shell, Side};

/// Что цикл делает после ответа: читает следующую строку или выходит.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Continue,
    Quit,
}

/// Одна строка протокола: `command` и остаток строки `rest`. Семьи спрашиваются по очереди;
/// незнакомая команда — `unknown-command`, а не тишина: агент обязан увидеть, что опечатался.
pub(crate) fn handle(
    shell: &mut Shell,
    out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Control {
    if let Some(control) = screen::handle(shell, out, command, rest) {
        return control;
    }
    if let Some(control) = panes::handle(shell, out, command, rest) {
        return control;
    }
    if let Some(control) = input::handle(shell, out, command, rest) {
        return control;
    }
    if let Some(control) = ops::handle(shell, out, command, rest) {
        return control;
    }
    if let Some(control) = text::handle(shell, out, command, rest) {
        return control;
    }
    if let Some(control) = dialogs::handle(shell, out, command, rest) {
        return control;
    }
    match command {
        // Диктор и агент спрашивают одно и то же: что произнести про состояние.
        // Дверь одна на три вопроса — `row`, `panel`, `dialog`.
        "spoken" => {
            match tn_shell::spoken::say(shell, rest.trim()) {
                Some(text) => {
                    let _ = writeln!(out, "{}", frame(&text));
                }
                None => {
                    let _ = writeln!(out, "error: nothing-to-say");
                }
            }
            Control::Continue
        }
        "quit" => {
            let _ = writeln!(out, "bye");
            let _ = writeln!(out, ".");
            Control::Quit
        }
        other => {
            let _ = writeln!(out, "error: unknown-command: {other}");
            Control::Continue
        }
    }
}

/// `Outcome` → строка протокола: `ok`, `question: …`, `error: …`, `queued: …`.
/// Один вид ответа на все двери — окно и агент читают одно и то же.
pub(super) fn report(out: &mut impl Write, outcome: Outcome) {
    match outcome {
        Outcome::Done => {
            let _ = writeln!(out, "ok");
        }
        Outcome::Quit => {
            let _ = writeln!(out, "ok");
        }
        // Работа не выполнена, а принята: агент обязан увидеть номер задачи,
        // чтобы дождаться её (`wait`) или отменить (`job cancel`).
        Outcome::Queued(id) => {
            let _ = writeln!(out, "queued: {id}");
        }
        Outcome::Question(title) => {
            // Не «ок»: работа ждёт ответа, и агент обязан это увидеть.
            let _ = writeln!(out, "question: {}", frame(&title));
        }
        Outcome::Error(message) => {
            let _ = writeln!(out, "error: {}", frame(&message));
        }
    }
}

/// Однострочный кадр из текста, в котором есть имя файла: имя может содержать перевод строки
/// (I18: пути не обязаны быть UTF-8, а тем более — однострочными), и без экранирования один
/// ответ `error: …` распадался бы на несколько строк протокола (аудит 011, 3.7). Перевод строки
/// и возврат каретки печатаются как два знака — обратный слеш и буква; сам обратный слеш не трогаем:
/// Windows-пути читаются как были.
pub(super) fn frame(text: &str) -> String {
    text.replace('\r', "\\r").replace('\n', "\\n")
}

/// Вид диалога для `state` — идентификатор, а не русская подпись.
pub(super) fn dialog_title_id(dialog: &tn_core::dialog::Dialog) -> &'static str {
    use tn_core::dialog::{ConfirmAction, DialogKind, MaskAction, NameAction};
    match dialog.kind {
        DialogKind::Name(NameAction::CreateDir) => "create-dir",
        DialogKind::Name(NameAction::CreateFile) => "create-file",
        DialogKind::Name(NameAction::Rename) => "rename",
        // Имя запроса — не имя файла: у `state.dialog.kind` своё слово.
        DialogKind::Name(NameAction::QuerySave) => "query-save",
        DialogKind::Name(NameAction::QueryRename) => "query-rename",
        DialogKind::Mask(MaskAction::Mark) => "mark-mask",
        DialogKind::Mask(MaskAction::Unmark) => "unmark-mask",
        DialogKind::Confirm(ConfirmAction::TrashDelete) => "confirm-delete",
        DialogKind::Confirm(ConfirmAction::PermanentDelete) => "confirm-delete-permanent",
        // Вопросы правки: «Сохранить изменения?» и «Заменить поверх чужой правки?».
        DialogKind::Confirm(ConfirmAction::EditorSave) => "confirm-editor-save",
        DialogKind::Confirm(ConfirmAction::EditorOverwrite) => "confirm-editor-overwrite",
        DialogKind::Confirm(ConfirmAction::EditorReload) => "confirm-editor-reload",
        DialogKind::Confirm(ConfirmAction::QueryReplace) => "confirm-query-replace",
        DialogKind::Confirm(ConfirmAction::LowSpace) => "confirm-low-space",
        // «Концы строк разные» — вопрос перед `F2` (`F4-17`).
        DialogKind::Confirm(ConfirmAction::EditorMixedEol) => "confirm-editor-mixed-eol",
        // «Убрать временные файлы прерванной операции».
        DialogKind::Confirm(ConfirmAction::RecoveryClean) => "confirm-recovery-clean",
        DialogKind::Confirm(ConfirmAction::RecoveryDismiss) => "confirm-recovery-dismiss",
        DialogKind::Confirm(ConfirmAction::JoinFiles) => "confirm-join",
        DialogKind::Confirm(ConfirmAction::TrashRestore) => "confirm-trash-restore",
        DialogKind::Confirm(ConfirmAction::Paste) => "confirm-paste",
        DialogKind::Confirm(ConfirmAction::Shortcut) => "confirm-shortcut",
        DialogKind::Conflict => "conflict",
        DialogKind::Filter => "filter",
        DialogKind::Properties => "properties",
        DialogKind::MassRename => "mass-rename",
        DialogKind::ColorReplace => "color-replace",
        DialogKind::Report | DialogKind::EditorSaveWarning => "report",
        DialogKind::Split => "split",
        DialogKind::Pick => "pick",
        DialogKind::Outline => "outline",
        DialogKind::Path => "path",
        DialogKind::Search => "search",
        DialogKind::FindText => "find-text",
        DialogKind::GotoLine => "goto-line",
        DialogKind::SaveViewAs => "save-view-as",
        DialogKind::SaveEditorAs => "save-editor-as",
        DialogKind::OpenEditorPath => "open-editor-path",
        DialogKind::Transfer { moving: false } => "transfer-copy",
        DialogKind::Transfer { moving: true } => "transfer-move",
        DialogKind::CompareTransfer => "compare-transfer",
        DialogKind::ReplaceText => "replace-text",
    }
}

/// Политика конфликта из аргумента: `ask` по умолчанию — «спросить», а не «затереть».
pub(super) fn conflict_policy(text: &str) -> Result<ConflictPolicy, String> {
    match text {
        "" | "ask" => Ok(ConflictPolicy::Ask),
        "overwrite" => Ok(ConflictPolicy::Overwrite),
        "skip" => Ok(ConflictPolicy::Skip),
        "keep-both" => Ok(ConflictPolicy::KeepBoth),
        "merge" => Ok(ConflictPolicy::Merge),
        other => Err(format!("unknown-conflict-policy: {other}")),
    }
}

/// Ошибка одной строкой и продолжение цикла: неверный глагол протокола — не повод умирать,
/// а точка после ответа принадлежит циклу.
pub(super) fn error_continue(out: &mut impl Write, message: &str) -> Control {
    let _ = writeln!(out, "error: {message}");
    let _ = out.flush();
    Control::Continue
}

#[cfg(test)]
mod tests {
    use super::frame;

    /// Кадр — одна строка при любом тексте: имя файла с переводом строки не рвёт протокол.
    #[test]
    fn frame_keeps_newlines_inside_one_line() {
        assert_eq!(frame("a\nb\r\nc"), "a\\nb\\r\\nc");
        assert_eq!(frame("C:\\dir\\file.txt"), "C:\\dir\\file.txt", "слеши не трогаем");
        assert_eq!(frame(""), "");
    }
}
