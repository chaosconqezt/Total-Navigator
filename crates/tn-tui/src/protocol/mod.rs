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
            let _ = writeln!(out, "question: {title}");
        }
        Outcome::NotImplemented(command) => {
            let _ = writeln!(out, "error: not-implemented: {}", command.id());
        }
        Outcome::Error(message) => {
            let _ = writeln!(out, "error: {message}");
        }
    }
}

/// Вид диалога для `state` — идентификатор, а не русская подпись.
pub(super) fn dialog_title_id(dialog: &tn_core::dialog::Dialog) -> &'static str {
    use tn_core::dialog::{ConfirmAction, DialogKind, MaskAction, NameAction};
    match dialog.kind {
        DialogKind::Name(NameAction::CreateDir) => "create-dir",
        DialogKind::Name(NameAction::CreateFile) => "create-file",
        DialogKind::Name(NameAction::Rename) => "rename",
        DialogKind::Mask(MaskAction::Mark) => "mark-mask",
        DialogKind::Mask(MaskAction::Unmark) => "unmark-mask",
        DialogKind::Confirm(ConfirmAction::TrashDelete) => "confirm-delete",
        DialogKind::Confirm(ConfirmAction::PermanentDelete) => "confirm-delete-permanent",
        // Вопросы правки: «Сохранить изменения?» и «Заменить поверх чужой правки?».
        DialogKind::Confirm(ConfirmAction::EditorSave) => "confirm-editor-save",
        DialogKind::Confirm(ConfirmAction::EditorOverwrite) => "confirm-editor-overwrite",
        DialogKind::Confirm(ConfirmAction::EditorReload) => "confirm-editor-reload",
        DialogKind::Conflict => "conflict",
        DialogKind::Filter => "filter",
        DialogKind::Properties => "properties",
        DialogKind::MassRename => "mass-rename",
        DialogKind::ColorReplace => "color-replace",
        DialogKind::Report => "report",
        DialogKind::Split => "split",
        DialogKind::Pick => "pick",
        DialogKind::Outline => "outline",
        DialogKind::Path => "path",
        DialogKind::Attributes => "attributes",
        DialogKind::Search => "search",
        DialogKind::FindText => "find-text",
        DialogKind::GotoLine => "goto-line",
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
