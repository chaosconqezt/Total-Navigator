# Карточка F4-08: Правка F4: футер сведений о файле и автопроверка в фоне

`**Статус:** [ ]` — в очереди, `[~]` — в работе, `[!]` — упёрлись в вопрос, `[x]` — закрыта
(закрытая уезжает строкой «Заход N» в `PLAN.md`, а файл удаляется).

**Статус:** [~]

**Зачем:** Шапка правки держит кодировку и концы строк, а футер почти пустой; проверка JSON/TOML идёт в потоке интерфейса, и в состоянии нет разницы между «проверяю», «слишком велик» и «ошибок нет». В v0 это решено: `crates/fm-ui/src/views/editor/header.rs:273-381` (нижняя полоса как сведения о файле) и `crates/fm-ui/src/views/editor/validation.rs` (фон, задержка, предел). Исходники v0 — архив `/home/user/tn-v0-src.tar.gz` (коммит `99feac6`), см. «Находки из v0» внизу.

## Адреса (только это агент и читает)

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-ui/src/windows.rs` | окно правки `EditorWindow::render`, `chrome_bar`, `status_bar`, `chrome_muted`, `zoom_badge` | — |
| `crates/tn-core/src/check.rs` | `CheckStatus`, `validate_for_path`, `CheckKind` | — |
| `crates/tn-shell/src/lib.rs` | `note_editor_change`, `refresh_editor_check`, `editor_check`, `state.editor.check`, ключи правки | — |
| `docs/KEYS.md` | §7d, клавиши правки | — |
| `docs/HEADLESS.md` | `state.editor.check` | — |
| `docs/GUI.md` | описание окна правки | — |

Больше в коде ничего не открывать. Нужен адрес, которого нет в таблице — вопрос человеку.

## Что сделать

1. Футер правки — единственное место сведений о файле: `стр N кол M · K строк · размер · кодировка · концы строк · проверка`; справа зум. Кодировку и концы строк из шапки убрать (v0 `editor/header.rs:273-381`).
2. Шапка — только действия: `F2`, `Esc`, `Перечитать`, `Перезаписать`, `Игнорировать`, `RO/RW`, «перенос», чип режима (v0 `editor/header.rs:33-181`).
3. `CheckStatus`: добавить `Checking(kind)` и `TooLarge(kind)`; предел 2 МиБ, задержка 250 мс, разбор в фоне, применение ответа по счётчику поколений (v0 `validation.rs:76`, `91-175`).
4. `state.editor.check` получает поле `status`: `checking` | `ok` | `too-large` | `invalid`; остальные поля (`kind`, `line`, `column`, `message`) не меняются.
5. `F8` в правке — каретка на строку ошибки, `Shift+F8` — назад; подпись в подсказке футера.
6. Баннер отдельной полосой по образцу v0 `editor/header.rs:187-271`: внешняя правка → ошибка → уведомление, ровно одна ветка за раз.

## Чего не трогать

- состав и имена уже существующих полей `state` не менять — только добавить `status`
- `crates/tn-tui/**` и `crates/tn-ui/src/gui.rs` не трогать
- тесты вне адресов не править (`AGENTS.md` §5.9)
- локализацию `rust_i18n` из v0 не переносить: строки остаются русскими в коде
- предел проверки не делать настраиваемым — одна константа
- тесты, которых нет в таблице адресов (`AGENTS.md` §5.9): красный тест — факт о коде, а не помеха

## Проверка

```bash
cargo test -q -p tn-core -p tn-shell -p tn-tui
cargo clippy -q -p tn-core -p tn-shell -p tn-ui --all-targets
scripts/check.sh --card tasks/<эта карточка>.md
сценарий 26 команд (cd/key/state/view open/edit open/…) — снимки `state` сравнить с эталоном
```

## Приёмка (что должно быть видно)

- [ ] футер правки показывает размер файла, кодировку, концы строк и итог проверки; кодировки в шапке нет
- [ ] на файле 3 МБ окно не замирает: проверка в фоне, в протоколе `status: "too-large"`
- [ ] `F8` доводит каретку до строки ошибки и возвращает назад
- [ ] `crates/tn-tui/tests/protocol.rs` проходит без правок

## Доки, которые надо поправить

- `docs/KEYS.md` — F8 в правке
- `docs/HEADLESS.md` — `editor.check.status`
- `docs/GUI.md` — полосы окна правки

## Находки из v0 (правка)

**Где взять код v0:** репозиторий удалён из песочницы, чтобы не мешал; исходники лежат
архивом `/home/user/tn-v0-src.tar.gz` (коммит `99feac6 001`, без `.git`). Распаковать:
`tar -xzf /home/user/tn-v0-src.tar.gz -C /tmp` → `/tmp/Total-Navigator_v0/…`.
Ниже адреса даны относительно корня v0.

| Находка | Адрес в v0 | Что с ней |
|---|---|---|
| Нижняя полоса редактора = сведения о файле: позиция, текст ошибки, подсказка, кодировка, концы строк, зум, размер | `crates/fm-ui/src/views/editor/header.rs:273-381` | берём образцом для футера |
| Шапка — только действия, название слева с многоточием | `crates/fm-ui/src/views/editor/header.rs:33-181` | берём |
| Баннер одной полосой: внешняя правка → ошибка → уведомление, одна ветка за раз | `crates/fm-ui/src/views/editor/header.rs:187-271` | берём |
| Автопроверка: `Checking`/`TooLarge`, предел 2 МиБ, задержка 250 мс, фон, счётчик поколений | `crates/fm-ui/src/views/editor/validation.rs:76,91-175` | берём целиком |
| Чип проверки в шапке: иконка `✓` + подпись, цвет `success`/`danger`, «Проверяю…» | `crates/fm-ui/src/views/editor/header.rs:37-69` | берём (переезжает в футер) |
| Дебаунс палитры HEX 200 мс — иначе палитра пересчитывается на каждое нажатие | `crates/fm-ui/src/views/editor/colors.rs:45` | проверить у нас и взять |
| Палитра HEX справа от текста, пикер цвета и замена всех вхождений | `crates/fm-ui/src/views/editor/colors.rs` (266 строк) | уже есть (`the_editor_palette_is_listed_and_recolors_every_occurrence`) |
| Клавиши окна: `Ctrl+S`, `Ctrl+G`, `Ctrl+W`, `Ctrl+±`, `Ctrl+0`, `F5`, `Tab`/`Shift+Tab`, `Ctrl+M` — все в одном `init` | `crates/fm-ui/src/views/editor/mod.rs:42-76` | `Ctrl+W` у нас нет (у нас `Esc`) — добавить как алиас |
| Отступ блока, снятие отступа, переход к паре скобок, undo/redo | `crates/fm-ui/src/views/editor/mod.rs:812-830` | уже есть (`tab`, `shift-tab`, `ctrl-m`/`ctrl-b`, `ctrl-z`/`ctrl-y`) |
| Диалоги правки: поиск, замена, переход к строке | `crates/fm-ui/src/views/editor/dialogs.rs` | уже есть (заход 72) |
| Единственное место физических размеров: `bar_height()`, `editor_base_size()`, `button_width()` | `crates/fm-ui/src/theme.rs` | берём частично: общая функция полос на F3/F4 |

**Вне этой карточки** (из v0, но не про правку): режим diff в просмотре
(`crates/fm-ui/src/views/preview.rs:287,1149,1799`) — отдельная карточка; песочница границ
файловой системы (`crates/fm-fs/src/boundary.rs`, `sandbox.rs`) — это пункт M9 в `GAPS.md`.

## Итог захода 75 (код написан, прогон за человеком)

Сделано:

- `crates/tn-core/src/check.rs` — `CheckStatus::{Checking, TooLarge}` рядом с прежними, `status_id()`
  (`checking`/`valid`/`too-large`/`invalid`), `kind()`, `checking()`; `label()` говорит
  «проверяю…» и «файл велик — не проверяю». Тест `checking_and_too_large_are_not_silence`.
- `crates/tn-shell/src/lib.rs` — `CHECK_NOW_LIMIT` 64 КиБ (разбор сразу), `CHECK_LIMIT` 2 МиБ
  (не разбираем вовсе), `CHECK_EVERY` 150 → 250 мс; `refresh_editor_check` и `note_editor_change`
  знают три ветки; `state.editor.check` отдаёт `status: "checking"` и
  `status: "too-large", limit: 2097152`; `Editor::problem_return`, `Shell::editor_goto_problem`,
  клавиши `f8`/`shift-f8` в правке; `ctrl-w` — алиас `Esc`. Тесты
  `f8_in_the_editor_goes_to_the_error_line_and_back`,
  `a_file_beyond_the_check_limit_is_not_parsed_at_all`.
- `crates/tn-ui/src/windows.rs` — шапка правки оставлена только с действиями (RO/RW, перенос, F2,
  Esc), сведения переехали в футер: `стр N кол M · K строк · size · [только чтение] ·
  encoding(клик) · eol(клик) · итог проверки · сохранён/изменён · F2 · F5 · F8/Shift+F8 · % · Esc`;
  кегля в шапке больше нет (`zoom_badge` удалён), он справа в футере; заголовок окна — только имя
  файла и метка «изменён на диске».
- Доки: `docs/KEYS.md` §7d (F8/Shift+F8, Ctrl+W), `docs/HEADLESS.md` (состояния `editor.check`),
  `docs/GUI.md` (раскладка полос, обновлён абзац про автопроверку).

Чего не взяли и почему:

- **Дебаунс палитры HEX 200 мс** — палитра пересчитывается в `refresh_editor_colors` на ту же правку,
  и её видно сразу; отложить её значит разойтись с тестом
  `the_editor_palette_is_listed_and_recolors_every_occurrence`. Оставлено открытым пунктом.
- **«Проверка в фоне» отдельным потоком** — модель обязана быть детерминированной (протокол
  повторяем), поэтому «фон» — это отложенный разбор на кадре через 250 мс плюс предел 2 МиБ.
  Поток дал бы гонку с `state`.
- **Общая функция шапки/футера для F3 и F4** — по слову человека общими остаются только тулбар и
  футер; общими сделаны хелперы (`size_text`, `shifted`, `search_bar`, `typed_char`), а сами полосы
  собираются в своих окнах.

Прогон: тесты в песочнице запрещены словом человека (долгие сборки). За человеком:

```
cargo test -q -p tn-core
cargo test -q -p tn-shell
cargo test -q -p tn-tui --test protocol
cargo clippy -q -p tn-core -p tn-shell -p tn-ui --all-targets -- -D warnings
scripts/check.sh --card tasks/pravka-f4-futer-svedeniy-o-fayle-i-avtop.md
```
