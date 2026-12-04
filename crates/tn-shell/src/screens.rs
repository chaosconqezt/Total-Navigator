//! Экраны, у которых была только дверь протокола (`FM-95`).
//!
//! `I16` велит: фича сначала наблюдаема протоколом, потом рисуется. Заход 136 закрыл
//! обратное направление для четырёх дверей, но сверка всех 76 дверей нашла ещё пять, у
//! которых **не было даже `Command`**: корзина, восстановление после аварии, остатки
//! прерванных операций, одинаковые файлы. Человек за окном не мог ни увидеть их, ни
//! нажать — а `F8` тихо кладёт файлы в корзину, откуда их не достать без протокола.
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

use std::path::PathBuf;

use tn_core::dialog::Dialog;
use tn_fs::trashcan::TrashedItem;

use crate::{Outcome, PickAction, Shell};

impl Shell {
    /// **Корзина** (`FM-92`): что лежит, где лежало и сколько занимает.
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
        let lines: Vec<String> = items
            .iter()
            .map(|item| trash_line(item))
            .collect();
        self.pending_pick = Some(PickAction::TrashRestore);
        let prompt = format!("Записей: {}", items.len());
        self.dialog_open(Dialog::pick("Корзина", lines, Some(prompt)))
    }

    /// Вернуть строку корзины на место (`FM-95`): путь — единственное, что связывает
    /// строку списка с записью, идентификатор `.trashinfo` человеку не нужен.
    pub(crate) fn trash_restore_pick(&mut self, chosen: &str) -> Outcome {
        // Строка списка — исходный путь целиком: разбирать нечего.
        let path = PathBuf::from(chosen);
        match self.trash_restore(std::slice::from_ref(&path)) {
            Ok(report) => {
                let done = report.restored.len();
                if done == 0 {
                    return Outcome::Error(format!(
                        "trash-restore-failed: {}",
                        report.failed.len()
                    ));
                }
                Outcome::Done
            }
            Err(error) => Outcome::Error(error.wire()),
        }
    }

    /// **Остатки прерванных операций** (`FM-62`): `.tn-part` в обеих панелях.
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
        self.dialog_open(Dialog::pick(
            "Остатки прерванных операций",
            lines,
            Some("Уборка — пункт «Убрать остатки операций»".to_string()),
        ))
    }

    /// **Возврат после аварии** (`FM-62`): что не закончилось по журналу.
    ///
    /// Дверь `recovery` печатает строки; окну — тот же текст отчётом. `Enter` ничего не
    /// делает: команды `recovery restore` и `recovery clean` — отдельные действия, и
    /// ставить их на `Enter` в списке значило бы сделать возврат данных случайным.
    pub fn open_recovery(&mut self) -> Outcome {
        let text = self.recovery_text();
        self.dialog_open(Dialog::report("Возврат после аварии", text, None))
    }

    /// **Одинаковые файлы** (`FM-61`): запустить поиск той же дверью, что протокол.
    ///
    /// Показывать последний отчёт без вопроса было бы хуже, чем не показывать ничего:
    /// человек нажал пункт и решил бы, что это ответ про **сейчас**. Поэтому пункт
    /// ставит задачу (`find_duplicates`, хеши — `Confirm::Hash`), идёт она в очереди,
    /// а отчёт приходит сам — окном, тем же путём, что у сравнения снимков.
    pub fn open_duplicates(&mut self) -> Outcome {
        self.find_duplicates(tn_fs::dupes::Confirm::Hash)
    }
}

/// Строка списка корзины — **исходный путь**: единственное, что связывает строку
/// с записью и не требует разбора при возврате.
fn trash_line(item: &TrashedItem) -> String {
    item.original.display().to_string()
}
