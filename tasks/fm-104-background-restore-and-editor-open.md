# Карточка FM-104: вернуть из корзины и открыть F4 вне UI-потока

**Вид:** правка   **Тема:** операции   **Приоритет:** P1   **Ждёт:** —   **Вместе с:** FM-99   **Проверка:** тест

**Исходный пункт:** I24 (часть оставшихся синхронных дверей). Сохранить соседние области A17/A18/A10/A15/A29/A31 в FM-99; чтение selection-файла A9/A20 уже в FM-100/FM-87.

## Адреса

- `crates/tn-shell/src/jobs.rs`: `ReportWork`, `ReportDone`, `run_report_task`, `enqueue_report`, доставка завершения по ID; тесты `jobs::tests` только для отчётной работы этой задачи.
- `crates/tn-shell/src/queue.rs`: `take_job_result`, `wait_jobs`, получение результата конкретной фоновой работы; queue-тесты только для этого контракта.
- `crates/tn-shell/src/tools.rs`: `queue_trash_restore_selected`, `trash_restore_selected`.
- `crates/tn-shell/src/screens.rs`: GUI-путь выбора и постановки `TrashRestore`; `crates/tn-shell/src/tests/screens.rs`: его тесты.
- `crates/tn-shell/src/editor.rs`: F4 background enqueue, editor install и stale guard; `crates/tn-shell/src/dialogs.rs`: продолжение `EditorIntent::OpenBackground` после подтверждения save/discard/cancel; `crates/tn-shell/src/lib.rs` и `crates/tn-shell/src/boot.rs`: request/editor generation и pending-request state; `crates/tn-shell/src/jobs.rs`/`crates/tn-shell/src/queue.rs`: worker, отмена и применение результата.
- `crates/tn-fs/src/textfile.rs`: `TextFile`/`read_text_file` только если потребуется worker-safe результат; `crates/tn-fs/src/trashcan.rs`: `restore_selected` только для необходимой проверки/согласования `Control`.
- `crates/tn-core/src/edit.rs`: только публичное представление/версия буфера, если нужна проверка, что черновик не изменился во время F4-read.
- `crates/tn-tui/src/protocol/ops.rs`, `crates/tn-tui/src/protocol/text.rs`, `crates/tn-tui/src/protocol/dialogs.rs`, `crates/tn-tui/src/protocol/input.rs`, `crates/tn-tui/tests/protocol.rs`, `crates/tn-tui/tests/editor.rs`: headless-контракт и регрессии двух дверей этой задачи.
- `docs/HEADLESS.md`: действующий протокольный контракт.
- `docs/../AUDIT_OPEN.md`: §3, актуальный остаток I24.

**Статус:** [~] — GUI и headless/protocol возврат используют общую очередь `Jobs`/`Control`; F4 UI тоже ставит чтение в `Jobs`. У F4 есть request ID и guard по поколению редактора/revision буфера; отмена снимает pending-запрос и не даёт применить результат. Если файловый syscall уже начался, он может закончиться до того, как worker остановится. Dirty-editor разрешается до постановки чтения. Протокол сохраняет синхронный сценарий, дожидаясь своего ID. Headless/model tests пройдены, но визуальная GUI-приёмка, измерение медленного тома и Windows-корзина не выполнены.

## Подтверждено чтением кода

- `Shell::trash_restore_selected` остаётся синхронной внутренней дверью; GUI-выбор и headless-команда теперь используют `queue_trash_restore_selected` с общей `Jobs`/worker `Control`. GUI включает отчётный диалог, протокол — нет. `restore_selected` проверяет отмену между целями.
- Headless `trash-restore` отвечает `queued: <id>`; `wait <id>` забирает именно этот `Finished`, а не глобальный `last_job`, и возвращает restored/failed/left/canceled-отчёт. Однократное получение и два разных ID проверяются протокольной регрессией. История ограничена `Jobs` последними 16 завершениями: после вытеснения результат недоступен и команда честно отвечает `no-such-job`. Отмена до старта тоже даёт отчёт без обещания отката/выполнения.
- `open_edit_path_background` ставит чтение в `ReportWork::EditorOpen`; `run_editor_open` читает `TextFile` в worker, а UI применяет только совпадающие request/path/editor-generation/buffer-revision данные. Чтение больше не выполняется в F4 handler.
- Это проверено headless/model tests и статическим аудитом потока вызовов; длительность на конкретных медленных или сетевых носителях не измерена. Не объявлять runtime-зависание воспроизведённым.

## Решение по референсам

В Favnyr (`../reference-repos/Favnyr`) `crates/favnyr-gui/src/background_work.rs` выдаёт lease до запуска/отложенного продолжения; `bridge/shutdown.rs::pending` включает такие leases в решение о закрытии, а shutdown сначала отменяет работу и ждёт её завершения. Это полезно для lifetime/shutdown, но сам lease не заменяет отменяемую очередь.

Для TN предпочтительнее переиспользовать `Jobs`/`ReportWork`, а не заводить отдельный поток на каждый UI-путь: возврат передаёт существующий `Control` в `restore_selected`, сохраняет `RestoreReport` и обновляет панели только при доставке результата; F4-read получает request ID и применяет данные лишь к ещё актуальному чистому редактору после решения о dirty-buffer. Если работа всё же живёт вне `Jobs`, нужна учётная lease-семантика Favnyr, чтобы закрытие не обходило её. Код Favnyr не переносить (GPL-3.0-or-later); берём только архитектурный принцип.

## Объём работ

1. **Возврат GUI/headless унифицирован:** оба ставят `TrashRestore` в `Jobs`; отмена идёт через штатный `Control`, результат панели применяют только при доставке. Протокол сериализует отчёт через `wait <id>`, не смешивая задания.
2. Отчёт покрывает restored/failed/left/canceled, стартовая отмена названа явно. Частичный результат не откатывается. Добавлены тесты formatter-а, GUI-cancel-before-start, двух protocol ID и однократного получения.
3. **Выполнено:** чтение F4 вынесено в worker; pending request несёт request ID и поколение редактора, completion проверяет также путь и revision буфера. Старый редактор остаётся открытым, а изменённый после запроса буфер не заменяется.
4. **Выполнено:** существующий flow dirty-editor продолжает background open только после подтверждения Save/Discard; Cancel не запускает чтение. Повторное F4 для уже грязного того же файла — безопасный no-op.
5. Не включать сюда всё редакторское I/O автоматически: encoding reload, F3/F4 polling, сохранение и HEX-страницы отдельно трассировать и подтверждать.
6. Проверить headless двери, GUI-пути и события отмены/устаревшего ответа. Тесты модели не заменяют отдельную визуальную приёмку.

## Критерии готовности

- Ни возврат из корзины, ни чтение F4 не выполняют потенциально медленный syscall в обработчике кадра.
- Отмена и идентичность запроса видимы; частичное восстановление не называется полным.
- Несохранённый редактор не теряется, устаревшее чтение не применяется.
- Headless и GUI пользуются общей семантикой worker-задач; регрессии покрывают протокол/state и порядок эффектов.
- Runtime-проверки медленного тома, Unix-корзины и Windows-корзины учитываются отдельно от статического просмотра.
