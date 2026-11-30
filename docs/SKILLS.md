# Навыки GPUI Kit: что читать и когда

Навыки скачаны с `https://github.com/longbridge/gpui-kit` (ветка `main`), лежат локально в
`.agents/skills/`:

```text
.agents/skills/gpui-kit/SKILL.md              — вход: компоненты, механика GPUI, карта разделов
.agents/skills/gpui-kit/references/
    coding-guides.md   (911 строк) — нормативные правила: слои, владение состоянием, API, тесты
    conventions.md     (68)        — как выбрать конструктор, владельца состояния, событие, раскладку
    usage.md           (405)       — как подключается crate и слои
    recipes.md         (131)       — цельное приложение: состояние, подписки, оверлеи
    gpui/*.md          (21 файл)   — механика: element, entity, async, action, focus, event, context,
                                     global, layout-style, element-id, тесты (test*.md)
.agents/skills/gpui-kit-design-guides/SKILL.md (60) → references/design-guides.md — дизайн
```

Всего 29 файлов, ~10 000 строк. **Читать файл целиком почти никогда не нужно** — ниже маршрут
«задача → файл → раздел». Правило из самого навыка: не отвечать по памяти и не выдумывать
сигнатуры; если чего-то нет в навыке — смотреть `https://gpui-kit.com/llms.txt` и страницу
конкретного компонента `https://gpui-kit.com/component/{name}.md`.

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

## Чего не читаем

WASM-таргет, JS-расширения, графики, редактор кода с Tree-sitter, dock-раскладка — вне области
первой версии (`ARCHITECTURE.md` §9, `GAPS.md` §3). Если задача их коснётся, сначала меняем документ.

## Обновление навыков

1. Скачать свежие `skills/` из того же репозитория:
   `curl -sL https://codeload.github.com/longbridge/gpui-kit/tar.gz/refs/heads/main | tar xz --wildcards '*/skills/*'`
2. Проверить, что таблица выше всё ещё верна (`grep -n '^## ' references/coding-guides.md`), и
   поправить разделы, если они переехали.
3. Версия `gpui-kit` в `Cargo.toml` и версия навыков должны совпадать по мажору-минору; при
   подъёме крейта — поднять и навыки, иначе агент читает устаревший API.

## Очистка, которую уже сделали

- Из навыка не удалено ничего: файлы — дословные копии апстрима, их правка ломает обновление.
- «Оптимизация» сделана маршрутом: вместо чтения 10 000 строк — один файл и раздел в нём.
- Дальше чистим не файлы, а наше поведение: в `AGENTS.md` §3 — короткий список того, что
  обязательно к прочтению до первой строки, остальное берётся из маршрута выше.
