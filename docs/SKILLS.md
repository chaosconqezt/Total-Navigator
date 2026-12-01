# Навыки GPUI Kit: что читать и когда

Навыки скачаны с `https://github.com/longbridge/gpui-kit`, тег совпадает с `gpui-kit` в
`Cargo.lock` (версия и ref — в `.agents/skills/.gpui-kit-version`), лежат локально в `.agents/skills/`:

```text
.agents/skills/gpui-kit/SKILL.md              — вход: компоненты, механика GPUI, карта разделов
.agents/skills/gpui-kit/references/
    coding-guides.md   (911 строк) — нормативные правила: слои, владение состоянием, API, тесты
    conventions.md     (68)        — как выбрать конструктор, владельца состояния, событие, раскладку
    usage.md           (405)       — как подключается crate и слои
    recipes.md         (131)       — цельное приложение: состояние, подписки, оверлеи
    gpui/*.md          (22 файла)  — механика: element, entity, async, action, focus, event, context,
                                     global, layout-style, element-id, тесты (test*.md)
.agents/skills/gpui-kit-design-guides/SKILL.md (60) → references/design-guides.md — дизайн
```

Всего 29 файлов навыков, ~10 000 строк. **Читать файл целиком почти никогда не нужно** — ниже
маршрут «задача → файл → раздел».

## Источники: порядок

1. **Навык** — маршрут ниже. Не отвечать по памяти и не выдумывать сигнатуры.
2. **Точечно сайт**, если в навыке нет ответа:
   `https://gpui-kit.com/llms.txt` → `docs/coding-guides.md` / `component/{name}.md` /
   `docs/design-guides.md`. `llms-full.txt` — последнее средство, не для первого захода.
3. **Человек** — если нет и на сайте. Не гадать по исходникам.

## Куда не лезть

- исходники `gpui`, `gpui-kit`, `gpui-component`, `gpui-*` в `~/.cargo/registry/**`, `target/**`,
  `vendor/**` — не читать, не копировать, не вендорить;
- `gpui` отдельно в манифесты не добавлять: единственная прямая UI-зависимость —
  `gpui-kit = "0.12"` (`tn-ui`/`tn-app` под фичей `gui`, `tn-gui-tests` с `test-support`);
- файлы навыка не править: это дословные копии апстрима.

## Маршрут по задачам

| Задача | Читать | Раздел / что искать |
|---|---|---|
| Новый крейт, модуль, крупная фича | `references/coding-guides.md` | «Architecture at a glance», «Rules for coding agents», затем раздел по теме |
| Выбор компонента, раскладка, плотность, состояния | `design-guides/SKILL.md` → `references/design-guides.md` | всегда до первой вёрстки |
| Какое состояние где живёт | `coding-guides.md` | «State ownership», «Understand GPUI's phases and contexts» |
| `RenderOnce` или `Entity<T>` | `coding-guides.md` | «Choose the right unit» |
| Список, таблица, большие данные | `coding-guides.md` + `gpui/element-patterns.md` | «Lists, tables, and large data», раздел про `VirtualList`/delegates |
| Клавиши, действия, привязки | `gpui/action.md` | `actions!`, keybinding, dispatch, контексты |
| Фокус, возврат фокуса | `gpui/focus-handle.md` | trap и восстановление после модалки |
| Фон, отмена, поколения | `gpui/async.md` | `cx.spawn`, `background_spawn`, `Task`, отмена |
| События, подписки между вьюхами | `gpui/event.md` | `cx.emit`, `cx.subscribe`, `DismissEvent` |
| Стабильные идентификаторы элементов | `gpui/element-id.md` | домен вместо индекса |
| Стили и токены темы | `coding-guides.md` + `gpui/layout-style.md` | «Theme and styling», `cx.theme()` |
| Диалоги, попапы, оверлеи | `references/conventions.md` + `recipes.md` | overlay-слои, `open_dialog`, `Root` |
| Тесты | `coding-guides.md` + `gpui/test.md`, `test-examples.md`, `test-reference.md` | что тестировать и как |
| Ошибки и падения на ревью | `coding-guides.md` | «Common failure modes», «Implementation checklist» |
| Публичный API, имена | `coding-guides.md` | «Public API design», «File and naming conventions» |

## Чего не читаем (вне области)

WASM-таргет, JS-расширения, графики, редактор кода с Tree-sitter, dock-раскладка — вне области
первой версии (`ARCHITECTURE.md` §9, `GAPS.md` §3). Если задача их коснётся, сначала меняем документ.

## Обновление и новые навыки

Агенту разрешено самому скачивать и обновлять навыки — без отдельного разрешения на каждый раз.
Маркер версии — `.agents/skills/.gpui-kit-version`.

1. `scripts/check-skills.sh` — навык и `gpui-kit` в `Cargo.lock` совпадают по мажору-минору;
   заодно запрещает прямую зависимость `gpui` в манифестах.
2. `scripts/update-skills.sh [ref]` — скачать тег `v<версия>` (по умолчанию из `Cargo.lock`),
   заменить `gpui-kit` и `gpui-kit-design-guides`, переписать маркер. В конце сам зовёт проверку.
3. После обновления сверить таблицу маршрута: `grep -n '^## ' references/coding-guides.md`,
   число файлов и строк в шапке. Разделы переехали — поправить таблицу.
4. Новый навык не из этого апстрима — сначала спросить человека: источник и лицензия попадают в
   `REFERENCES.md` или в отчёт.
5. В отчёте указать: что скачано, откуда, какая версия, какие разделы маршрута поправлены.

## Очистка, которую уже сделали

- Из навыка не удалено ничего: файлы — дословные копии апстрима, их правка ломает обновление.
- «Оптимизация» сделана маршрутом: вместо чтения 10 000 строк — один файл и раздел в нём.
- Дальше чистим не файлы, а наше поведение: в `AGENTS.md` §2 и §5 — что читать и что запрещено,
  остальное берётся из маршрута выше.
