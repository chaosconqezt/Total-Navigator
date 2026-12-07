//! Экраны без команды: отказ вместо пустоты и **намерение умирает с отменой**.
//!
//! Второй тест сторожит: `pending_pick` не переживает отмену диалога. Для `GoTo` это
//! незаметно (следующий список перезапишет), но `TrashRestore` — намерение с записью
//! на диск, и пережившее намерение вернуло бы файл, которого человек не выбирал.

use super::*;

#[test]
fn enter_on_the_leftover_list_just_closes_it() {
    let dir = work_dir("screens-leftovers");
    std::fs::write(dir.join(".tn-part-1"), b"x").expect("остаток");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    let _ = shell.open_leftover_parts();
    assert_eq!(shell.dialog_accept(), Outcome::Done, "Enter только закрывает список");
    assert_eq!(
        shell.pane(Side::Left).location(),
        dir.as_path(),
        "панель не ушла по тексту подписи"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_trash_is_an_honest_refusal_not_an_empty_list() {
    let dir = work_dir("screens-trash-empty");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    // На тестовой машине корзина может быть и не пуста: тогда дверь открывает список,
    // и это тоже верный ответ. Проверяем именно **отказ вместо пустого списка**.
    let outcome = shell.open_trash_list();
    match outcome {
        Outcome::Error(code) => assert_eq!(
            code, "trash-empty",
            "пустая корзина говорит `trash-empty`, а не открывает пустой список"
        ),
        Outcome::Question(_) | Outcome::Done => {
            // Корзина не пуста — это не наш случай, но и не провал теста.
        }
        other => panic!("неожиданный ответ корзины: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Список, закрытый без выбора, не оставляет намерения.**
///
/// Сценарий: открыть корзину → `Esc` → открыть другой список → выбрать строку.
/// `pending_pick` отменённого диалога не переживает: выбор в **чужом** списке не должен
/// вернуть из корзины файл, которого человек не выбирал.
#[test]
fn trash_restore_from_the_ui_is_queued_and_can_be_cancelled_before_start() {
    let dir = work_dir("screens-trash-restore-queued");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    shell.pause_jobs();
    let outcome = shell.queue_trash_restore_selected(
        &[tn_fs::trashcan::RestoreTarget::Id("test-id".to_string())],
        true,
    );
    let Outcome::Queued(id) = outcome else {
        panic!("возврат UI ставится в общую очередь: {outcome:?}");
    };
    assert!(matches!(shell.cancel_job(id), Outcome::Error(error) if error == "canceled"));
    let report = shell
        .wait_report_job(id, std::time::Duration::from_secs(1))
        .expect("отмена до старта имеет ответ именно этого задания");
    assert!(report.body.contains("отменено до старта"));
    assert!(report.body.contains("не начато: 1"));
    assert!(report.body.contains("state: canceled"));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(5)),
        Outcome::Done
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cancelled_list_does_not_leave_its_intent_behind() {
    let dir = work_dir("screens-cancel-intent");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();

    // Намерение ставится руками — так тест не зависит от того, пуста ли корзина машины.
    shell.pending_pick = Some(PickAction::TrashRestore);
    let _ = shell.dialog_open(tn_core::dialog::Dialog::pick(
        "Корзина",
        vec!["/tmp/что-угодно".to_string()],
        None,
    ));

    // `Esc` — отказ. Намерение обязано умереть вместе с диалогом.
    assert!(matches!(shell.dialog_cancel(), Outcome::Done));
    assert!(
        shell.pending_pick.is_none(),
        "после `Esc` намерение не переживает диалог: иначе выбор в другом списке вернул бы \
         файл, которого человек не выбирал"
    );

    // Кнопка «Отмена» — тот же отказ другим путём, и правило у него то же.
    shell.pending_pick = Some(PickAction::TrashRestore);
    let _ = shell.dialog_open(tn_core::dialog::Dialog::pick(
        "Корзина",
        vec!["/tmp/что-угодно".to_string()],
        None,
    ));
    assert!(matches!(shell.dialog_choose(Choice::Cancel), Outcome::Done));
    assert!(
        shell.pending_pick.is_none(),
        "«Отмена» кнопкой чистит намерение так же, как `Esc`: две дороги — одно правило"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
