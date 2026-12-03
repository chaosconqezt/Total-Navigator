# Карточка FM-86: матрица отказов — норма, отмена, ошибка посередине, внешнее изменение

**Вид:** правка   **Тема:** надёжность   **Приоритет:** P0   **Ждёт:** —   **Вместе с:** FM-56, FM-57

`**Статус:** [x] — **сделано в заходе 85**: пустых ячеек «— нет» не осталось.` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает в `archive/`, её итог — строка «Заход N» в `docs/JOURNAL.md`).

**Статус:** [ ]

**Зачем:** у каждого критичного сценария видно, что доказано, а что нет: ячейка матрицы либо называет
тест, либо честно говорит «не проверено» с причиной (нет второго тома, нет Windows). Пропуск перестаёт
быть невидимым.

## Матрица (наполнена 03.12, заход 85)

Столбцы: **норма**, **отмена**, **ошибка посередине**, **внешнее изменение**. Пустая ячейка — не
«наверное, работает», а «теста нет»; причина названа рядом с тестом.

| Операция | Норма | Отмена | Ошибка посередине | Внешнее изменение |
|---|---|---|---|---|
| удаление в корзину | `permanent_delete_removes_tree_and_trash_mode_is_available` | `a_canceled_trash_removal_names_what_already_went_to_the_trash` | `a_remove_that_fails_on_a_later_path_names_what_was_already_deleted` | `removal_refuses_a_different_element_under_the_same_path` |
| удаление окончательное | то же | `a_canceled_permanent_removal_names_what_is_already_gone` | то же | то же |
| копирование | `copied_tree_matches_the_source_byte_for_byte` | `cancel_publishes_nothing_and_planted_parts_stay_visible` | `an_interrupted_copy_of_a_directory_names_what_it_created` | `ask_publication_does_not_overwrite_a_file_created_during_copy` |
| перенос внутри тома | `move_on_one_volume_is_rename_not_copy` | `a_canceled_move_on_one_volume_leaves_the_rest_in_place` | `a_move_that_stops_on_the_second_entry_names_what_already_moved_and_keeps_the_source` | `a_child_edited_after_the_copy_stops_the_move` |
| перенос между томами | `move_across_devices_copies_verifies_and_removes_the_source` | `a_canceled_move_across_volumes_names_what_already_moved` | `a_move_across_volumes_that_stops_on_a_pipe_names_what_moved` | `cross_device_move_keeps_a_source_changed_after_copying`, `a_move_across_volumes_asks_before_taking_an_occupied_name` |
| перезапись | `overwrite_after_the_dialog_does_not_take_a_different_destination` | `overwrite_with_a_matching_snapshot_still_works` | `an_overwrite_that_stops_on_the_second_entry_names_what_was_replaced` | `overwrite_after_the_dialog_does_not_take_a_different_destination` |
| разбиение | `a_canceled_split_names_the_parts_it_already_made` | то же | `a_split_that_stops_on_a_taken_name_says_nothing_was_done` | `a_split_that_stops_on_a_taken_name_says_nothing_was_done` |
| склейка частей | `join_refuses_a_gap_in_the_series` | `a_canceled_join_names_the_half_made_file` | `a_join_that_meets_a_special_file_on_the_way_names_the_half_file` | `a_join_that_meets_a_directory_where_a_part_should_be_names_the_half_file` |

Платформа: **все** строки прогнаны на Unix (Linux, песочница); три исключения — `delete` в корзину,
FIFO-тесты и `EXDEV`-тесты, они `unix` по устройству. Ячейки **Windows** — «не проверено» с причиной,
это работа `FM-57`; в матрице они не притворяются проверенными (см. `FS-SAFETY.md` §9б).

Отдельно: `delete` в корзину, FIFO и второй том печатают `SKIP`/причину, если окружения нет, —
зелёный тест без окружения не считается доказательством, и это видно в выводе (`--nocapture`).

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-fs/tests/audit_regressions.rs` | образцы тестов отказа и подмены | целиком |
| `crates/tn-fs/tests/ops.rs` | конфликты, `EXDEV`, удаление | ~150–450 |
| `crates/tn-fs/src/ops.rs` | `remove`, `remove_exact`, `run_copy`, `one_entry` | — |
| `docs/FS-SAFETY.md` | §9 — таблица «тест → что доказывает» | §9 |

## Что сделать

1. Закрыть пустые ячейки **отмены** для удаления, переноса и склейки: отмена до работы, посреди работы,
   после последнего файла; отчёт обязан назвать сделанное и остаток (`FM-84`).
2. Закрыть пустые ячейки **ошибки посередине** для переноса между томами и перезаписи: подложить отказ на
   втором файле и проверить, что сделанное названо, а источник и назначение не разъехались молча.
3. Внешнее изменение для переноса между томами: подменить назначение после копии, до снятия источника.
4. Каждая новая строка — сразу в `FS-SAFETY.md` §9 с платформой (`unix`, `windows`, `все`); сводная
   таблица «обещание — механизм — тест — платформа» уже заведена (§9б, заход 80) и **заполняется отсюда**:
   её пустые клетки «Windows» — это и есть работа этой карточки вместе с `FM-57`.

## Чего не трогать

- `FM-57` (паритет двух ОС) и `FM-56` (что на слово): эта карточка их **наполняет**, а не заменяет.
- Тесты, которых нет в таблице адресов.

## Доказано

- все четыре столбца у всех восьми операций — по таблице выше, тестами, а не чтением кода.

## На слово

- **Windows**: ни одной ячейки, прогнанной на Windows, — это `FM-57`, и в `§9б` она так и записана.
- `SKIP` без второго тома: тест зелёный, но ничего не доказал — причина видна в выводе.

## Проверка

```bash
cargo test -p tn-fs -p tn-shell -p tn-tui
cargo test -p tn-tui --test docs
```

## Приёмка (что должно быть видно)

- [ ] в матрице не осталось пустых ячеек без причины: либо тест, либо «нет и почему»;
- [ ] у каждой строки названа платформа;
- [ ] `FS-SAFETY.md` §9 совпадает с матрицей (сторож `docs` зелёный).

## Доки, которые надо поправить

- `docs/FS-SAFETY.md` §9 — платформа у каждой строки, «не проверено» вместо пропуска.
- `docs/GAPS.md` §2 — что осталось непроверенным и почему.
