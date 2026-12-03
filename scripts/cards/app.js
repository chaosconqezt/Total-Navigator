// Дерево карточек: слева — группы по виду, справа — карточка полями и текстом.
// Никаких фреймворков: файл открывается с того же сервера, что и API.

const GROUPS = [
  { kind: "правка", title: "Аудиты" },
  { kind: "фича", title: "Фичи" },
  { kind: "долг", title: "Долги" },
  { kind: "идея", title: "Идеи" },
];
const STATUS_TEXT = { " ": "в очереди", "~": "в работе", "!": "вопрос", x: "закрыта" };
const PRIORITY_ORDER = { P0: 0, P1: 1, P2: 2, P3: 3, "": 9 };

const EMBEDDED = (() => {
  try {
    return JSON.parse(document.getElementById("data").textContent || "{}");
  } catch {
    return {};
  }
})();

let state = {
  cards: EMBEDDED.cards || [],
  themes: EMBEDDED.themes || ["операции", "надёжность", "поиск", "панели", "окна", "редактор", "диалоги", "платформа", "доки", "идеи"],
  kinds: EMBEDDED.kinds || ["правка", "фича", "идея", "долг"],
  priorities: EMBEDDED.priorities || ["P0", "P1", "P2", "P3"],
  current: null,
  editing: false,
  query: "",
  collapsed: new Set(),
  readonly: false,
};

const el = (tag, attrs = {}, ...children) => {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value);
  }
  for (const child of children) if (child) node.append(child);
  return node;
};

async function api(path, payload) {
  const response = payload
    ? await fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(payload) })
    : await fetch(path);
  return response.json();
}

// ---------------------------------------------------------------- дерево

function visible(card) {
  if (!state.query) return true;
  const haystack = `${card.id} ${card.title} ${card.theme}`.toLowerCase();
  return haystack.includes(state.query.toLowerCase());
}

function renderTree() {
  const container = document.getElementById("groups");
  container.replaceChildren();

  for (const group of GROUPS) {
    const cards = state.cards
      .filter((card) => card.kind === group.kind && visible(card))
      .sort((a, b) => (PRIORITY_ORDER[a.priority] ?? 9) - (PRIORITY_ORDER[b.priority] ?? 9) || a.id.localeCompare(b.id));
    if (!cards.length) continue;

    const collapsed = state.collapsed.has(group.kind);
    const items = el("div", { class: "items" });
    for (const card of cards) {
      const blocked = card.blocked_by.length > 0;
      const row = el(
        "div",
        {
          class: `item${blocked ? " blocked" : ""}${state.current?.id === card.id ? " active" : ""}`,
          onclick: () => openCard(card.id),
          title: card.deps.length ? `ждёт: ${card.deps.join(", ")}` : card.file,
        },
        el("span", { class: `badge ${card.priority}`, text: card.priority || "—" }),
        el("span", { class: "label", text: card.title }),
        blocked ? el("span", { class: "hold", text: "⏸ " + card.blocked_by.join(",") }) : null,
        el("span", { class: "id", text: card.id })
      );
      items.append(row);
    }

    const head = el(
      "div",
      {
        class: "group-title",
        onclick: () => {
          state.collapsed.has(group.kind) ? state.collapsed.delete(group.kind) : state.collapsed.add(group.kind);
          renderTree();
        },
      },
      el("span", { class: "arrow", text: "▾" }),
      el("span", { text: group.title }),
      el("span", { class: "count", text: String(cards.length) })
    );

    container.append(el("div", { class: `group${collapsed ? " collapsed" : ""}` }, head, items));
  }

  document.getElementById("foot").textContent =
    `${state.cards.length} открытых · заблокировано ${state.cards.filter((c) => c.blocked_by.length).length}`;
}

// ---------------------------------------------------------------- карточка

async function openCard(id) {
  let card = state.cards.find((item) => item.id === id) || null;
  if (!card || !card.body) {
    const data = await api(`/api/card?id=${encodeURIComponent(id)}`);
    if (data.error) return alert(data.error);
    card = data.card;
  }
  state.current = card;
  state.editing = false;
  renderTree();
  renderCard();
}

// Мини-разметка: заголовки, списки, таблицы, код, жирный и `код` внутри строки.
function inline(text) {
  const holder = el("span");
  const pattern = /(`[^`]+`|\*\*[^*]+\*\*)/g;
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    holder.append(document.createTextNode(text.slice(last, match.index)));
    const token = match[0];
    if (token.startsWith("**")) holder.append(el("b", { text: token.slice(2, -2) }));
    else holder.append(el("code", { text: token.slice(1, -1) }));
    last = match.index + token.length;
  }
  holder.append(document.createTextNode(text.slice(last)));
  return holder;
}

function renderMarkdown(source) {
  const root = el("div", { class: "body" });
  const lines = source.split("\n");
  let i = 0;

  const flushList = (ordered, items) => {
    const list = el(ordered ? "ol" : "ul");
    for (const item of items) list.append(el("li", {}, inline(item)));
    root.append(list);
  };

  while (i < lines.length) {
    const line = lines[i];

    if (line.startsWith("```")) {
      const code = [];
      i += 1;
      while (i < lines.length && !lines[i].startsWith("```")) code.push(lines[i++]);
      i += 1;
      root.append(el("pre", {}, el("code", { text: code.join("\n") })));
      continue;
    }

    if (/^\|/.test(line) && /^\|[\s:|-]+\|?$/.test(lines[i + 1] || "")) {
      const header = line.split("|").slice(1, -1).map((cell) => cell.trim());
      const table = el("table");
      const headRow = el("tr");
      for (const cell of header) headRow.append(el("th", {}, inline(cell)));
      table.append(el("thead", {}, headRow));
      i += 2;
      const body = el("tbody");
      while (i < lines.length && /^\|/.test(lines[i])) {
        const cells = lines[i].split("|").slice(1, -1).map((cell) => cell.trim());
        const row = el("tr");
        for (const cell of cells) row.append(el("td", {}, inline(cell)));
        body.append(row);
        i += 1;
      }
      table.append(body);
      root.append(table);
      continue;
    }

    const heading = line.match(/^(#{1,4})\s+(.*)$/);
    if (heading) {
      root.append(el(`h${Math.min(heading[1].length + 1, 4)}`, {}, inline(heading[2])));
      i += 1;
      continue;
    }

    if (/^[-*]\s+/.test(line)) {
      const items = [];
      while (i < lines.length && /^[-*]\s+/.test(lines[i])) items.push(lines[i++].replace(/^[-*]\s+/, ""));
      flushList(false, items);
      continue;
    }

    if (/^\d+\.\s+/.test(line)) {
      const items = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i])) items.push(lines[i++].replace(/^\d+\.\s+/, ""));
      flushList(true, items);
      continue;
    }

    if (/^>\s?/.test(line)) {
      const quoted = [];
      while (i < lines.length && /^>\s?/.test(lines[i])) quoted.push(lines[i++].replace(/^>\s?/, ""));
      root.append(el("blockquote", {}, inline(quoted.join(" "))));
      continue;
    }

    if (line.trim() === "") {
      i += 1;
      continue;
    }

    const paragraph = [];
    while (i < lines.length && lines[i].trim() !== "" && !/^(#{1,4}\s|[-*]\s|\d+\.\s|>|\||```)/.test(lines[i])) {
      paragraph.push(lines[i++]);
    }
    const text = paragraph.join(" ");
    // Легенда «`**Статус:** [ ]` — в очереди…» повторяется в каждой карточке и в чтении мешает:
    // статус и так стоит полем выше. Строку `**Статус:** [ ]` показываем без префикса — в ней
    // часто есть своё: «критично: молчаливая потеря данных».
    if (/^`\*\*Статус:\*\*/.test(text)) continue;
    const plain = text.replace(/^\*\*Статус:\*\*\s*\[.\]\s*[—-]?\s*/, "").trim();
    if (plain !== text) {
      if (plain) root.append(el("p", { class: "status-note" }, inline(plain)));
      continue;
    }
    root.append(el("p", {}, inline(text)));
  }

  return root;
}

function selectField(label, name, options, value, onChange) {
  const select = el("select", { onchange: (event) => onChange(event.target.value) });
  for (const option of options) {
    const node = el("option", { value: option, text: option });
    if (option === value) node.selected = true;
    select.append(node);
  }
  return el("label", {}, document.createTextNode(label), select);
}

function renderCard() {
  const card = state.current;
  const pane = document.getElementById("pane");
  if (!card) return;

  const title = el("h1", { text: `${card.id} · ${card.title}` });
  const sub = el("div", {
    class: "sub",
    text: `статус: ${STATUS_TEXT[card.status] || card.status} · тема: ${card.theme || "—"} · файл: tasks/${card.file}`,
  });

  const meta = el("div", { class: "meta" });
  meta.append(
    selectField("Вид", "kind", state.kinds, card.kind, (value) => (card.kind = value)),
    selectField("Тема", "theme", state.themes, card.theme, (value) => (card.theme = value)),
    selectField("Приоритет", "priority", state.priorities, card.priority, (value) => (card.priority = value)),
    // Где карточка закрывается: `тест` — прогоном, `окно` — только человеком на живой машине.
    // Список закрытый: он же в `docs/tasks/_TEMPLATE.md` и в стороже `docs.rs`.
    selectField("Проверка", "check", ["—", "тест", "окно"], card.check || "—", (value) => (card.check = value))
  );

  const deps = el("label", {}, document.createTextNode("Ждёт (ID через запятую)"));
  const depsInput = el("input", { value: card.deps.join(", ") || "—", placeholder: "FM-43" });
  deps.append(depsInput);
  meta.append(deps);

  const withField = el("label", {}, document.createTextNode("Вместе с"));
  const withInput = el("input", { value: card.with || "—" });
  withField.append(withInput);
  meta.append(withField);

  const statusLabel = el("label", {}, document.createTextNode("Статус"));
  const statusSelect = el("select");
  for (const [value, text] of Object.entries(STATUS_TEXT)) {
    const option = el("option", { value: value === " " ? " " : value, text });
    if (value === card.status) option.selected = true;
    statusSelect.append(option);
  }
  statusLabel.append(statusSelect);
  meta.append(statusLabel);

  const blockers = el("div", { class: "chips" });
  if (card.blocked_by.length) {
    for (const id of card.blocked_by) blockers.append(el("span", { class: "chip blocked", text: `ждёт ${id}` }));
  } else {
    blockers.append(el("span", { class: "chip free", text: "не заблокирована" }));
  }
  if (card.blocks.length) blockers.append(el("span", { class: "chip", text: `держит ${card.blocks.join(", ")}` }));
  meta.append(blockers);

  const note = el("span", { class: "note" });

  const toolbar = el("div", { class: "toolbar" });
  const saveButton = el("button", {
    class: "primary",
    text: "Сохранить",
    onclick: async () => {
      const body = state.editing ? pane.querySelector("textarea.editor").value : card.body;
      const payload = {
        id: card.id,
        Вид: card.kind,
        Тема: card.theme,
        Приоритет: card.priority,
        "Ждёт": depsInput.value.trim() || "—",
        "Вместе с": withInput.value.trim() || "—",
        Проверка: card.check || "—",
        body,
      };
      if (state.readonly) return alert("Только чтение: страница открыта как файл. Запустите сервер: python3 scripts/cards.py");
      const result = await api("/api/card", payload);
      if (result.error) return alert(result.error);
      state.current = result.card;
      note.textContent = "сохранено";
      await refresh();
      renderCard();
    },
  });
  const editButton = el("button", {
    text: state.editing ? "Читать" : "Править текст",
    onclick: () => {
      card.body = state.editing ? pane.querySelector("textarea.editor").value : card.body;
      state.editing = !state.editing;
      renderCard();
    },
  });
  const closeButton = el("button", {
    text: "Закрыть карточку",
    onclick: () => closeDialog(card, statusSelect.value),
  });
  const copyButton = el("button", {
    text: "Копировать для агента",
    onclick: async () => {
      const text = `# Карточка ${card.id}: ${card.title}\n\n**Вид:** ${card.kind}   **Тема:** ${card.theme}   **Приоритет:** ${card.priority}   **Ждёт:** ${card.deps.join(", ") || "—"}   **Вместе с:** ${card.with || "—"}   **Проверка:** ${card.check || "—"}\n${card.body}`;
      try {
        await navigator.clipboard.writeText(text);
        note.textContent = "скопировано — вставьте агенту";
      } catch {
        showText("Для агента", text);
      }
    },
  });

  toolbar.append(saveButton, editButton, closeButton, copyButton, el("span", { class: "spacer" }), note);

  const content = state.editing
    ? el("textarea", { class: "editor" })
    : renderMarkdown(card.body);
  if (state.editing) content.value = card.body;

  pane.replaceChildren(title, sub, meta, toolbar, content);

  statusSelect.addEventListener("change", () => {
    if (state.editing) {
      const area = pane.querySelector("textarea.editor");
      area.value = area.value.replace(/(\*\*Статус:\*\*\s*\[).(\])/, `$1${statusSelect.value}$2`);
    } else {
      card.body = card.body.replace(/(\*\*Статус:\*\*\s*\[).(\])/, `$1${statusSelect.value}$2`);
      card.status = statusSelect.value;
    }
    note.textContent = "статус в тексте изменён — не забудьте «Сохранить»";
  });
}

function showText(title, text) {
  const dialog = el("dialog");
  const area = el("textarea");
  area.value = text;
  dialog.append(
    el("h3", { text: title }),
    el("div", { class: "note", text: "Скопируйте текст и вставьте агенту (буфер обмена в этом окне недоступен)." }),
    area,
    (() => {
      const actions = el("div", { class: "actions" });
      const close = el("button", { class: "primary", text: "Готово", onclick: () => dialog.close() });
      actions.append(el("button", { text: "Выделить всё", onclick: () => area.select() }), close);
      return actions;
    })()
  );
  document.body.append(dialog);
  dialog.showModal();
  dialog.addEventListener("close", () => dialog.remove());
  area.focus();
  area.select();
}

// ---------------------------------------------------------------- закрытие и новая карточка

function closeDialog(card, status) {
  const dialog = el("dialog");
  dialog.append(
    el("h3", { text: `Закрыть ${card.id}?` }),
    el("label", { text: "Строка для PLAN.md (одна, коротко)" }),
    (() => {
      const input = el("input", { placeholder: "что сделано, одной строкой" });
      dialog.result = input;
      return input;
    })(),
    el("div", {
      class: "note",
      text: "Файл уедет в archive/ (агент туда не заходит). Строку журнала вставите в docs/PLAN.md сами — здесь она только копируется.",
    }),
    (() => {
      const actions = el("div", { class: "actions" });
      actions.append(
        el("button", { text: "Отмена", onclick: () => dialog.close() }),
        el("button", {
          class: "primary",
          text: "Закрыть и скопировать строку",
          onclick: async () => {
            const result = await api("/api/close", { id: card.id, result: dialog.result.value });
            if (result.error) return alert(result.error);
            try {
              await navigator.clipboard.writeText(result.line);
            } catch {
              showText("Строка для PLAN.md", result.line);
            }
            dialog.close();
            state.current = null;
            await refresh();
            document.getElementById("pane").replaceChildren(
              el("div", { class: "empty" }, el("p", { text: `${card.id} закрыта и убрана в archive/.` }))
            );
          },
        })
      );
      return actions;
    })()
  );
  document.body.append(dialog);
  dialog.showModal();
  dialog.addEventListener("close", () => dialog.remove());
  dialog.result.value = `${card.title.toLowerCase()} — сделано`;
  dialog.result.focus();
}

function newDialog() {
  const dialog = el("dialog");
  const idInput = el("input", { placeholder: "FM-72" });
  const titleInput = el("input", { placeholder: "короткое название" });
  const bodyInput = el("textarea", { placeholder: "можно вставить текст карточки целиком — он ляжет телом" });
  const kindSelect = el("select");
  for (const kind of state.kinds) kindSelect.append(el("option", { value: kind, text: kind }));
  const themeSelect = el("select");
  for (const theme of state.themes) themeSelect.append(el("option", { value: theme, text: theme }));
  const prioritySelect = el("select");
  for (const priority of state.priorities) prioritySelect.append(el("option", { value: priority, text: priority }));

  const wrap = (label, node) => el("div", {}, el("label", { text: label }), node);

  dialog.append(
    el("h3", { text: "Новая карточка" }),
    el("div", { class: "row" }, wrap("ID", idInput), wrap("Вид", kindSelect), wrap("Приоритет", prioritySelect)),
    wrap("Заголовок", titleInput),
    wrap("Тема", themeSelect),
    wrap("Тело (Markdown как есть)", bodyInput),
    (() => {
      const actions = el("div", { class: "actions" });
      actions.append(
        el("button", { text: "Отмена", onclick: () => dialog.close() }),
        el("button", {
          class: "primary",
          text: "Создать",
          onclick: async () => {
            const payload = {
              id: idInput.value.trim(),
              title: titleInput.value.trim(),
              вид: kindSelect.value,
              тема: themeSelect.value,
              приоритет: prioritySelect.value,
              body: bodyInput.value,
            };
            const result = await api("/api/new", payload);
            if (result.error) return alert(result.error);
            dialog.close();
            await refresh();
            openCard(result.card.id);
          },
        })
      );
      return actions;
    })()
  );
  document.body.append(dialog);
  dialog.showModal();
  dialog.addEventListener("close", () => dialog.remove());
  idInput.focus();
}

// ---------------------------------------------------------------- старт

function showBanner(text) {
  const banner = document.getElementById("banner");
  banner.textContent = text;
  banner.hidden = !text;
  document.getElementById("new").disabled = state.readonly;
}

async function refresh() {
  let data;
  try {
    data = await api("/api/cards");
  } catch {
    state.readonly = true;
    showBanner("Страница открыта как файл: видно дерево, правка недоступна. Запустите python3 scripts/cards.py и откройте http://127.0.0.1:8777");
    renderTree();
    return;
  }
  if (data.error) {
    state.readonly = true;
    showBanner(`Сервер ответил ошибкой: ${data.error}`);
    renderTree();
    return;
  }
  state.readonly = false;
  showBanner("");
  state.cards = data.cards;
  state.themes = data.themes;
  state.kinds = data.kinds;
  state.priorities = data.priorities;
  if (state.current) {
    const fresh = state.cards.find((card) => card.id === state.current.id);
    if (fresh) state.current = { ...state.current, ...fresh, body: state.current.body };
  }
  renderTree();
}

document.getElementById("search").addEventListener("input", (event) => {
  state.query = event.target.value;
  renderTree();
});
document.getElementById("new").addEventListener("click", newDialog);

refresh();
