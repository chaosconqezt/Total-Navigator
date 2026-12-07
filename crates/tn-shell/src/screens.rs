//! Экраны, у которых была только дверь протокола.
//!
//! `I16` велит: фича сначала наблюдаема протоколом, потом рисуется. Двери без `Command`
//! (корзина, восстановление после аварии, остатки прерванных операций, одинаковые файлы)
//! из окна были недостижимы: `F8` тихо кладёт файлы в корзину, откуда их не достать без
//! протокола. Эти экраны дают вход из окна той же дверью, что протокол.
//!
//! ## Правило этих экранов
//!
//! Экран **только рассказывает и спрашивает**. Он не удаляет, не перезаписывает и не
//! переносит без второго шага: список открывается `Dialog::pick`, выбор строки —
//! `pending_pick` → вопрос/действие. Там, где без записи не обойтись (возврат корзины),
//! действие идёт **той же дверью**, что протокол (`trash_restore`), а не своим путём:
//! второго механизма для одного действия не бывает.
//!
//! ## Почему списком, а не строкой
//!
//! Двери печатают текст (`recovery`, `parts`, `trash-list`) — агенту так удобнее. Человеку
//! нужен список с курсором: он выбирает строку и жмёт `Enter`. Оба вида рисуются из одного
//! состояния: строки собираются здесь и из них же строится текст отчёта.

use tn_core::dialog::{ConfirmAction, Dialog};
use tn_fs::trashcan::TrashedItem;

use crate::{Outcome, PickAction, Shell};

impl Shell {
    /// **Корзина**: что лежит, где лежало и сколько занимает.
    ///
    /// `Enter` на строке — вернуть запись на место (вопрос `TrashRestore`). Пустая
    /// корзина — не ошибка, а честный ответ: окно говорит «пусто», а не молчит, как
    /// `trash-list` с `trash: none`.
    pub fn open_trash_list(&mut self) -> Outcome {
        let items = match self.trash_items() {
            Ok(items) => items,
            Err(error) => return Outcome::Error(error.wire()),
        };
        if items.is_empty() {
            return Outcome::Error("trash-empty".to_string());
        }
        // Строка списка — **сам исходный путь**. Размер и время ушли бы в ту же строку
        // суффиксом, и разбирать её обратно при возврате пришлось бы разбором — а имя
        // файла может содержать что угодно. Путь узнаётся человеком и связывает строку
        // с записью без догадок; размер и дата — в `trash-list` для агента.
        let lines: Vec<String> = items.iter().map(|item| trash_line(item)).collect();
        self.pending_pick = Some(PickAction::TrashRestore);
        let prompt = format!("Записей: {}", items.len());
        self.dialog_open(Dialog::pick("Корзина", lines, Some(prompt)))
    }

    /// Вернуть выбранную запись корзины: строка включает и исходный путь, и ID,
    /// поэтому одинаковые исходные пути не превращаются в неоднозначный выбор.
    pub(crate) fn trash_restore_pick(&mut self, chosen: &str) -> Outcome {
        let items = match self.trash_items() {
            Ok(items) => items,
            Err(error) => return Outcome::Error(error.wire()),
        };
        let matches: Vec<_> = items
            .iter()
            .filter(|item| trash_line(item) == chosen)
            .collect();
        if matches.len() != 1 {
            return Outcome::Error("trash-restore-selection-changed".to_string());
        }
        let target = tn_fs::trashcan::RestoreTarget::Id(matches[0].id.clone());
        // Возврат — запись на диск: сначала вопрос с исходным путём, задача — по «да».
        // Протокольная дверь (`queue_trash_restore_selected`) остаётся без вопроса:
        // там выбор уже сделал вызывающий явно.
        self.pending_trash_restore = Some(vec![target]);
        self.dialog_open(Dialog::confirm(
            ConfirmAction::TrashRestore,
            &[matches[0].original.display().to_string()],
        ))
    }

    /// **Остатки прерванных операций**: `.tn-part` в обеих панелях.
    ///
    /// Дверь `parts` печатает пути; окну нужен список, чтобы человек увидел, откуда
    /// они, и решил, убирать ли. Уборка — `clean_parts` (та же дверь, что `⌘`/протокол):
    /// здесь только показ.
    pub fn open_leftover_parts(&mut self) -> Outcome {
        let mut lines: Vec<String> = Vec::new();
        for side in [crate::Side::Left, crate::Side::Right] {
            let root = self.pane(side).location().to_path_buf();
            for path in self.leftover_parts(side) {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                lines.push(format!("{name} — {}", root.display()));
            }
        }
        if lines.is_empty() {
            return Outcome::Error("no-leftovers".to_string());
        }
        // Убирать отсюда нельзя: удаление файлов — не то, что делают клавишей просмотра.
        // Пункт «Убрать остатки операций» остаётся отдельным действием со своим вопросом.
        // Строки списка — подписи «имя — корень»: Enter их не выполняет, только закрывает.
        self.pending_pick = Some(PickAction::Info);
        self.dialog_open(Dialog::pick(
            "Остатки прерванных операций",
            lines,
            Some("Уборка — пункт «Убрать остатки операций»".to_string()),
        ))
    }

    /// **Возврат после аварии**: что не закончилось по журналу.
    ///
    /// Дверь `recovery` печатает строки; окну — тот же текст отчётом. `Enter` ничего не
    /// делает: команды `recovery restore` и `recovery clean` — отдельные действия, и
    /// ставить их на `Enter` в списке значило бы сделать возврат данных случайным.
    pub fn open_recovery(&mut self) -> Outcome {
        let text = self.recovery_text();
        self.dialog_open(Dialog::report("Возврат после аварии", text, None))
    }

    /// **Одинаковые файлы**: запустить поиск той же дверью, что протокол.
    ///
    /// Показывать последний отчёт без вопроса было бы хуже, чем не показывать ничего:
    /// человек нажал пункт и решил бы, что это ответ про **сейчас**. Поэтому пункт
    /// ставит задачу (`find_duplicates`, хеши — `Confirm::Hash`), идёт она в очереди,
    /// а отчёт приходит сам — окном, тем же путём, что у сравнения снимков.
    pub fn open_duplicates(&mut self) -> Outcome {
        self.find_duplicates(tn_fs::dupes::Confirm::Hash)
    }
}

/// Строка списка корзины содержит читаемый исходный путь и ID для выбора записи-дубля.
fn trash_line(item: &TrashedItem) -> String {
    format!("запись {} — {}", item.id, item.original.display())
}

#[cfg(test)]
mod trash_line_tests {
    use super::*;

    #[test]
    fn duplicate_original_paths_have_distinct_selectable_rows() {
        let first = TrashedItem {
            id: "/trash/info/report.trashinfo".to_string(),
            original: "/home/user/report.txt".into(),
            deleted_at: 10,
            size: Some(1),
            entries: None,
        };
        let second = TrashedItem {
            id: "/other-volume/.Trash-1000/info/report.trashinfo".to_string(),
            ..first.clone()
        };
        assert_ne!(trash_line(&first), trash_line(&second));
        assert!(trash_line(&first).contains(&first.original.display().to_string()));
        assert!(trash_line(&first).contains(&first.id));
    }
}
