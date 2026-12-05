# Референсы: что берём и чего нельзя

Четыре чужих менеджера описаны здесь; локальные reference-checkouts лежат рядом с проектом в
`../reference-repos/` (только чтение). **Кода оттуда в проекте нет и не будет** — берём решения.
Заимствованное оформляется абзацем в `ARCHITECTURE.md` со ссылкой на файл-источник, а не
скопированным файлом. Favnyr уже есть в локальном checkout и теперь включён в карту решений.

| Репозиторий | Стек | Лицензия | Что можно | Что нельзя |
|---|---|---|---|---|
| `reference-repos/strata` (lgse/strata) | Rust + GTK4 | **MIT** | идеи, схемы, названия сущностей; при переносе кода — уведомление об авторстве | — |
| `reference-repos/MTT-File-Manager-RUST` (MTTamurex) | Rust + GPUI | **Apache-2.0** | то же + патентная оговорка | — |
| `neondeex/atlas-filemanager` (локального checkout нет) | Rust + GPUI | **AGPL-3.0** | **только чтение и идеи** | код и дословную структуру не переносить; проверять лицензионную политику до любого заимствования |
| [`reference-repos/Favnyr`](https://github.com/GlitchAwakened/Favnyr) (GlitchAwakened) | Rust + Slint | **GPL-3.0-or-later** | **только чтение и идеи** | код и дословную структуру не переносить: сильный copyleft несовместим с политикой проекта |

## strata — что смотреть

- `docs/architecture.md` — принципы слоёв: «model product concepts, not widgets», «make stale work
  harmless», «stream bounded results», «prefer concrete code until variation is real», «preserve
  native paths», «observability as design». Основа нашего `ARCHITECTURE.md`.
- `docs/keymap.md` — правило «первая привязка — primary, её показывают меню и подсказки»; список
  того, что нельзя переназначить. Совпало с нашим выводом независимо — значит правило верное.
- `docs/file-providers.md` — поставщики как возможности (локальный диск, архивы, сеть) вместо
  «VFS на всё».
- `docs/preview-sandbox.md`, `docs/performance-baseline.md`, `docs/testing.md` — границы превью,
  измеримые ориентиры, организация проверок.
- `crates/strata-{core,fs,preview,desktop}` — как разложены адаптеры.

Не берём: GTK-специфику, порталы XDG (у нас Windows в приоритете), их QA-инфраструктуру.

## mtt — что смотреть

- `src/{domain,application,app,ui,infrastructure}` — четырёхслойная раскладка и состояние **по
  фичам**: `app/dual_panel.rs`, `app/tabs`, `app/command_palette/`, `app/folder_size_state/`,
  `app/copy_panel_state.rs`. Папка на фичу вместо одного бог-объекта.
- `crates/mtt-copy-engine` — движок копирования отдельным крейтом: `conflicts/`, `moving/`,
  `path_resolution/`, `control/`. Образец границы «тяжёлый движок отдельно от UI».
- `crates/mtt-search-service`, `mtt-search-protocol` — как разделяют поиск и протокол к нему.
- `src/workers` — по воркеру на фоновое дело.

Не берём: систему внешних просмотрщиков (pdf/video/xlsx процессами), mpv-пайплайн, дисковый
анализатор — вне области первой версии.

## atlas — что смотреть

- `ARCHITECTURE.md` — самый короткий и самый полезный документ из первоначально изученных трёх: «`model` без рантайма»,
  «весь ввод через `Action`», «фон отвечает через `BgResult`», «никакого `std::fs` на пути рендера»,
  «никаких `unwrap` в коде приложения», «никаких `Rc<RefCell>`».
- `crates/atlas-ui/src/input/action.rs` — один большой `Action`-enum и `process_actions`.
- `crates/atlas-model` — модель без IO: как выглядят `Location`, `Entry`, снимки состояния.

Не берём: облачные расширения, рантайм расширений, индексацию поиска всего диска.

## Favnyr — четвёртый вариант для поиска решений

Локальный checkout есть в `../reference-repos/Favnyr`. README и карта исходников проверены
точечно; это ещё не полный аудит проекта. По конкретной задаче смотреть реализацию и её тесты:

- Массовое переименование и preview конфликтов: `crates/favnyr-core/src/bulk_rename/`
  (включая `transform.rs`, `execute.rs`, `platform.rs`, `tests.rs`), связка UI —
  `crates/favnyr-gui/src/bridge/bulk_rename.rs` и
  `crates/favnyr-gui/src/ui/bulk_rename.slint`.
- Рабочие пространства и tab groups: `crates/favnyr-core/src/{workspace.rs,tab_groups.rs}`;
  UI и перенос вкладок — `crates/favnyr-gui/src/bridge/tabs/`.
- Фоновая работа и завершение: `crates/favnyr-gui/src/background_work.rs`, `transfer.rs`,
  `bridge/shutdown.rs`.
- Быстрый просмотр и миниатюры: `crates/favnyr-gui/src/bridge/preview/`,
  `crates/favnyr-core/src/thumbnail/` и их тесты.

Искать конкретный приём, а не переносить код или дословную структуру. Лицензия —
GPL-3.0-or-later.

## Правило сверки

Перед решением «как сделать X» полезно посмотреть, как X решён у четырёх (пути — если рефы на месте):

```bash
grep -rn "struct .*Location" ../reference-repos/strata/src ../reference-repos/MTT-File-Manager-RUST/src | head
grep -RniE 'rename|workspace|thumbnail' ../reference-repos/Favnyr/README.md ../reference-repos/Favnyr/crates | head -60
# Atlas — только если его checkout отдельно появился рядом в reference-repos/
```

Читаем ровно тот файл, который отвечает на вопрос, и фиксируем вывод в нашем документе —
иначе через неделю никто не вспомнит, откуда взялось решение.

## Охват чтения

Первичный обзор первоначальных трёх референсов охватил ≈19 500 строк документации, содержательно
прочитано ≈1 200 (6 %); Favnyr добавлен позднее и в этот подсчёт не входит. Что именно прочитано и
что осталось — `GAPS.md` §4. Список идей ниже — лучший из найденного за один проход, а не
исчерпывающий: перед крупной вехой полезно открыть реф по теме.

## Карта: какой файл рефа читать под какую задачу

| Задача | Читать |
|---|---|
| Безопасность операций, имена, идентичность | `strata/filesystem-compatibility.md` (2 296 строк — читать разделами) |
| Раскладки клавиатур, подписи, добавление команды | `strata/keyboard-shortcuts.md`, `keymap.md` |
| Приоритет ввода, поиск по имени, `Esc` | `strata/keyboard-navigation.md` |
| Настройки: инициализация, область действия, вид по папке | `strata/preferences.md` |
| Тестовая стратегия, QA-режим, аудит I/O | `strata/testing.md` |
| Превью: пул, бюджеты, освобождение файлов | `strata/preview-sandbox.md`, `preview-panel-layout.md` |
| Архивы, сеть, корзина | `strata/archives.md`, `remote-sftp.md`, `trash-restore-testing.md` |
| Темы, i18n, упаковка | `strata/themes.md`, `internationalization.md`, `packaging.md` |
| Пользовательские действия | `strata/custom-actions.md` |
| Провайдеры файловых систем | `strata/file-providers.md` |
| Движок копирования: конфликты, переносы, пути | `mtt/crates/mtt-copy-engine/` |
| Инвентарь функций и режимов | `mtt/README.md` (374 строки, плотный список) |
| Слои и поток данных | `atlas/ARCHITECTURE.md` (63 строки — читается за пять минут) |
| Multi-pane UX, workspace/tab flows, batch rename, previews | `reference-repos/Favnyr/README.md` → модули и тесты `crates/favnyr-{core,gui}/` по карте выше |

## Свой старый код (`../Copirust`)

Это не референс, а наша собственная прежняя версия Total Navigator: лицензионных ограничений нет,
брать можно целиком или частями.
Коротко: переносим `fm-core` и `fm-fs`, **не** переносим `fm-ui` (там жили проблемы с ролями строк,
второй палитрой и меню-складом), каждый переехавший модуль получает тест в новом доме.
