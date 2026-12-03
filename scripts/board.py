#!/usr/bin/env python3
"""Локальная веб-панель задач, идей и документации Total Navigator.

Запуск:
    python3 scripts/board.py                 # http://127.0.0.1:8787
    python3 scripts/board.py --open          # открыть в браузере
    python3 scripts/board.py --port 9000     # другой порт

Два файла: scripts/board.py + scripts/board.html. Внешних зависимостей нет.
Источник правды — сами файлы roadmap/*_roadmap.md, tasks/*.md, docs/*.md и AGENTS.md.
"""

from __future__ import annotations

import argparse
import errno
import html as html_mod
import json
import os
import pathlib
import re
import sys
import tempfile
import threading
import urllib.parse
import webbrowser
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SCRIPT_DIR = pathlib.Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent
HTML_FILE = SCRIPT_DIR / "board.html"

AREAS: dict[str, dict[str, str]] = {
    "FM": {
        "code": "FM",
        "label": "Файловый менеджер",
        "short": "Панели · FM",
        "roadmap": "roadmap/FM_roadmap.md",
        "wish_hint": "Хотелки и идеи",
    },
    "F3": {
        "code": "F3",
        "label": "Просмотр F3",
        "short": "Просмотр · F3",
        "roadmap": "roadmap/VIEWER_roadmap.md",
        "wish_hint": "Хотелки и идеи",
    },
    "F4": {
        "code": "F4",
        "label": "Правка F4",
        "short": "Правка · F4",
        "roadmap": "roadmap/EDITOR_roadmap.md",
        "wish_hint": "Хотелки и идеи",
    },
}

PROCESS_DOCS = {
    "AGENTS.md",
    "docs/START.md",
    "docs/INDEX.md",
    "docs/PLAN.md",
    "docs/SKILLS.md",
    "docs/UNDO.md",
    "docs/PORT.md",
    "docs/PORT-BACKLOG.md",
    "docs/REFERENCES.md",
    "docs/SANDBOX.md",
    "docs/tasks/decided.md",
    "docs/tasks/_TEMPLATE.md",
}
PROCESS_LINE_LIMIT = 150

VALID_STATUSES = {" ", "~", "!", "x"}
VALID_KINDS = {"", "идея", "баг", "долг", "вопрос"}

# Формат строки бэклога:
# - [ ] **FM-12** [идея] Свободное место на диске — `tasks/slug.md`
ITEM_RE = re.compile(
    r"^(?P<indent>\s*)- \[(?P<status>[ ~!xX])\]\s+"
    r"(?:\*\*(?P<id>(?:FM|F3|F4)-\d+)\*\*\s+)?"
    r"(?:\[(?P<kind>идея|баг|долг|вопрос)\]\s+)?"
    r"(?P<body>.+?)\s*$"
)
CARD_TAIL_RE = re.compile(r"\s+[—–-]\s+`(tasks/[a-z0-9][a-z0-9._-]*\.md)`\s*$")
ANY_ID_RE = re.compile(r"\b(FM|F3|F4)-(\d+)\b")

TRANSLIT = {
    "а": "a", "б": "b", "в": "v", "г": "g", "д": "d", "е": "e", "ё": "yo",
    "ж": "zh", "з": "z", "и": "i", "й": "y", "к": "k", "л": "l", "м": "m",
    "н": "n", "о": "o", "п": "p", "р": "r", "с": "s", "т": "t", "у": "u",
    "ф": "f", "х": "h", "ц": "ts", "ч": "ch", "ш": "sh", "щ": "sch",
    "ъ": "", "ы": "y", "ь": "", "э": "e", "ю": "yu", "я": "ya",
}


def atomic_write(path: pathlib.Path, content: str) -> None:
    """Атомарная запись UTF-8 с завершающим переводом строки."""
    if content and not content.endswith("\n"):
        content += "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(content)
        os.replace(tmp_name, path)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise


def slugify(text: str, max_len: int = 40) -> str:
    out: list[str] = []
    for ch in text.lower():
        if ch in TRANSLIT:
            out.append(TRANSLIT[ch])
        elif "a" <= ch <= "z" or "0" <= ch <= "9":
            out.append(ch)
        else:
            out.append("-")
    slug = re.sub(r"-+", "-", "".join(out)).strip("-")
    if len(slug) > max_len:
        slug = slug[:max_len].rstrip("-")
    return slug or "zadacha"


def safe_rel_doc(rel: str) -> pathlib.Path:
    """Проверяет, что путь указывает на разрешённый .md-файл внутри репозитория."""
    clean = rel.strip().lstrip("/").replace("\\", "/")
    if not clean.endswith(".md") or ".." in clean.split("/"):
        raise ValueError(f"Недопустимый путь документа: {rel}")
    target = (REPO_ROOT / clean).resolve()
    try:
        norm_rel = target.relative_to(REPO_ROOT).as_posix()
    except ValueError as exc:
        raise ValueError(f"Путь выходит за пределы репозитория: {rel}") from exc

    allowed_existing = (
        norm_rel == "AGENTS.md"
        or norm_rel.startswith("roadmap/")
        or norm_rel.startswith("docs/")
        or norm_rel.startswith("tasks/")
    )
    if not allowed_existing:
        raise ValueError(f"Разрешены только AGENTS.md, roadmap/*.md, docs/*.md и tasks/*.md: {norm_rel}")

    # Защита от нарушения инвариантов crates/tn-tui/tests/docs.rs:
    if norm_rel.startswith("docs/tasks/") and norm_rel not in {"docs/tasks/_TEMPLATE.md", "docs/tasks/decided.md"}:
        raise ValueError("В docs/tasks/ допустимы только _TEMPLATE.md и decided.md (тест docs.rs); карточки кладутся в tasks/.")
    if norm_rel.startswith("docs/") and "/" not in norm_rel[5:] and not target.exists():
        raise ValueError("Новые файлы в docs/ требуют классификации в docs.rs и INDEX.md.")
    return target


def extract_headings(markdown: str) -> list[dict[str, object]]:
    headings: list[dict[str, object]] = []
    in_fence = False
    for idx, line in enumerate(markdown.splitlines(), start=1):
        if line.strip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        m = re.match(r"^(#{1,3})\s+(.+?)\s*$", line)
        if m:
            headings.append({
                "level": len(m.group(1)),
                "text": m.group(2),
                "line": idx,
            })
    return headings


def parse_card_summary(card_rel: str) -> dict[str, object] | None:
    p = REPO_ROOT / card_rel
    if not p.is_file():
        return None
    text = p.read_text(encoding="utf-8")
    lines = text.splitlines()
    title = lines[0].lstrip("# ").strip() if lines else card_rel
    st_m = re.search(r"(?m)^\*\*Статус:\*\*\s*\[(.)\]", text)
    status = st_m.group(1).lower() if st_m else " "
    sections: dict[str, str] = {}
    cur_h: str | None = None
    buf: list[str] = []
    for ln in lines[1:]:
        hm = re.match(r"^##\s+(.+?)\s*$", ln)
        if hm:
            if cur_h is not None:
                sections[cur_h] = "\n".join(buf).strip()
            cur_h = hm.group(1)
            buf = []
        elif cur_h is not None:
            buf.append(ln)
    if cur_h is not None:
        sections[cur_h] = "\n".join(buf).strip()
    return {
        "path": card_rel,
        "title": title,
        "status": status,
        "lines": len(lines),
        "why": sections.get("Зачем", ""),
        "addresses": sections.get("Адреса", ""),
        "todo": sections.get("Что сделать", ""),
        "dont_touch": sections.get("Чего не трогать", ""),
        "check": sections.get("Проверка", ""),
        "acceptance": sections.get("Приёмка", ""),
        "docs": sections.get("Доки", ""),
        "raw": text,
    }


def format_item_line(
    status: str,
    item_id: str | None,
    kind: str,
    title: str,
    card: str | None,
    indent: str = "",
) -> str:
    st = status.lower() if status.lower() == "x" else status
    if st not in VALID_STATUSES:
        st = " "
    parts = [f"{indent}- [{st}]"]
    if item_id:
        parts.append(f"**{item_id}**")
    if kind:
        parts.append(f"[{kind}]")
    clean_title = " ".join(title.strip().splitlines()).strip()
    # Убираем случайный хвост со ссылкой на карточку из самого текста
    clean_title = CARD_TAIL_RE.sub("", clean_title).strip()
    parts.append(clean_title)
    line = " ".join(parts)
    if card:
        line += f" — `{card}`"
    return line


def parse_roadmap(area: str) -> dict[str, object]:
    meta = AREAS[area]
    rel_path = meta["roadmap"]
    full_path = REPO_ROOT / rel_path
    text = full_path.read_text(encoding="utf-8") if full_path.exists() else ""
    lines = text.splitlines()

    milestones: list[dict[str, str]] = []
    sections: list[dict[str, object]] = []
    items: list[dict[str, object]] = []

    h2 = ""
    cur_sec: dict[str, object] | None = None
    in_fence = False

    for line_no, raw in enumerate(lines, start=1):
        if raw.strip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue

        m2 = re.match(r"^##\s+(.+?)\s*$", raw)
        if m2:
            h2 = m2.group(1)
            cur_sec = None
            continue

        if h2 == "Этапы" and raw.startswith("|"):
            cells = [c.strip() for c in raw.strip("|").split("|")]
            if len(cells) >= 4 and cells[0] not in {"ID", "---"} and not set(cells[0]) <= {"-"}:
                milestones.append({
                    "id": cells[0],
                    "title": cells[1],
                    "status": cells[2].strip("`[] ") or " ",
                    "notes": cells[3],
                })
            continue

        if h2 == "Бэклог":
            m3 = re.match(r"^###\s+(.+?)\s*$", raw)
            if m3:
                cur_sec = {
                    "title": m3.group(1),
                    "line": line_no,
                }
                sections.append(cur_sec)
                continue

            im = ITEM_RE.match(raw)
            if im:
                if cur_sec is None:
                    cur_sec = {"title": "Общее", "line": line_no}
                    sections.append(cur_sec)
                body = im.group("body")
                card: str | None = None
                cm = CARD_TAIL_RE.search(body)
                if cm:
                    card = cm.group(1)
                    body = body[: cm.start()].strip()
                status = im.group("status").lower() if im.group("status") in {"x", "X"} else im.group("status")
                item_id = im.group("id")
                kind = im.group("kind") or ""
                card_summary = parse_card_summary(card) if card else None
                items.append({
                    "id": item_id or f"{area}-UNNUM-{line_no}",
                    "numbered": bool(item_id),
                    "area": area,
                    "area_label": meta["label"],
                    "roadmap": rel_path,
                    "section": cur_sec["title"],
                    "line": line_no,
                    "status": status,
                    "kind": kind,
                    "title": body,
                    "card": card,
                    "card_exists": card_summary is not None if card else False,
                    "card_info": card_summary,
                })

    counts = {"todo": 0, "doing": 0, "blocked": 0, "done": 0, "total": len(items)}
    for it in items:
        st = it["status"]
        if st == " ":
            counts["todo"] += 1
        elif st == "~":
            counts["doing"] += 1
        elif st == "!":
            counts["blocked"] += 1
        elif st == "x":
            counts["done"] += 1

    return {
        "code": area,
        "label": meta["label"],
        "short": meta["short"],
        "roadmap": rel_path,
        "milestones": milestones,
        "sections": [s["title"] for s in sections],
        "items": items,
        "counts": counts,
        "next_id": next_area_id(area),
    }


def highest_id_number(area: str) -> int:
    max_num = 0
    scan_paths: list[pathlib.Path] = [
        REPO_ROOT / meta["roadmap"] for meta in AREAS.values()
    ]
    tasks_dir = REPO_ROOT / "tasks"
    if tasks_dir.is_dir():
        scan_paths.extend(sorted(tasks_dir.glob("*.md")))
    for extra in ("docs/PLAN.md", "docs/GAPS.md"):
        ep = REPO_ROOT / extra
        if ep.is_file():
            scan_paths.append(ep)

    for p in scan_paths:
        if not p.is_file():
            continue
        for m in ANY_ID_RE.finditer(p.read_text(encoding="utf-8")):
            if m.group(1) == area:
                max_num = max(max_num, int(m.group(2)))
    return max_num


def next_area_id(area: str) -> str:
    n = highest_id_number(area) + 1
    return f"{area}-{n:02d}"


def sync_card_header_and_status(card_rel: str, item_id: str | None, status: str, title: str | None = None) -> None:
    cp = REPO_ROOT / card_rel
    if not cp.is_file():
        return
    text = cp.read_text(encoding="utf-8")
    st = status.lower() if status.lower() == "x" else status
    if item_id:
        if title:
            clean_t = CARD_TAIL_RE.sub("", title).strip()
            text = re.sub(r"(?m)^# Карточка[^\n]*$", f"# Карточка {item_id}: {clean_t}", text, count=1)
        else:
            text = re.sub(r"^# Карточка(?:\s+(?:FM|F3|F4)-\d+)?:\s*", f"# Карточка {item_id}: ", text, count=1)
    text = re.sub(r"(?m)^\*\*Статус:\*\*\s*\[.\]", f"**Статус:** [{st}]", text, count=1)
    atomic_write(cp, text)


def build_card_markdown(
    item_id: str,
    area: str,
    title: str,
    status: str = " ",
    why: str = "",
    addresses: str = "",
    todo: str = "",
    dont_touch: str = "",
    check: str = "",
    acceptance: str = "",
    docs_note: str = "",
) -> str:
    rm = AREAS[area]["roadmap"]
    st = status.lower() if status.lower() == "x" else status
    why_txt = why.strip() or f"Реализовать пункт **{item_id}** («{title.strip()}») из `{rm}`."
    addr_txt = addresses.strip() or (
        "- _Уточнить файлы и функции перед началом работы (`crates/...`)._"
    )
    todo_txt = todo.strip() or f"1. {title.strip()}"
    dont_txt = dont_touch.strip() or "- Не менять смежные подсистемы и существующие тесты ради зелёного прогона (`AGENTS.md` §5.9)."
    check_txt = check.strip() or (
        "- `cargo test` и `cargo clippy --all-targets` — 0 провалов, 0 предупреждений.\n"
        "- Поведение проверено через headless-протокол `tn-tui` (`scripts/smoke.sh`)."
    )
    acc_txt = acceptance.strip() or f"- [ ] Выполнено и проверено требование `{item_id}`: {title.strip()}"
    docs_txt = docs_note.strip() or f"- `{rm}` — отметить `{item_id}` как `[x]`; закрытую карточку перенести строкой в `docs/PLAN.md` и удалить файл карточки."

    return (
        f"# Карточка {item_id}: {title.strip()}\n\n"
        f"**Статус:** [{st}] (`[ ]` не начато · `[~]` в работе · `[x]` готово · `[!]` блокер)\n\n"
        f"## Зачем\n\n{why_txt}\n\n"
        f"## Адреса\n\n{addr_txt}\n\n"
        f"## Что сделать\n\n{todo_txt}\n\n"
        f"## Чего не трогать\n\n{dont_txt}\n\n"
        f"## Проверка\n\n{check_txt}\n\n"
        f"## Приёмка\n\n{acc_txt}\n\n"
        f"## Доки\n\n{docs_txt}\n"
    )


def create_unique_card_file(
    item_id: str,
    area: str,
    title: str,
    status: str = " ",
    fields: dict[str, str] | None = None,
) -> str:
    fields = fields or {}
    base = slugify(title)
    tasks_dir = REPO_ROOT / "tasks"
    tasks_dir.mkdir(parents=True, exist_ok=True)
    candidate = f"tasks/{base}.md"
    idx = 2
    while (REPO_ROOT / candidate).exists():
        candidate = f"tasks/{base}-{idx}.md"
        idx += 1
    md = build_card_markdown(
        item_id=item_id,
        area=area,
        title=title,
        status=status,
        why=fields.get("why", ""),
        addresses=fields.get("addresses", ""),
        todo=fields.get("todo", ""),
        dont_touch=fields.get("dont_touch", ""),
        check=fields.get("check", ""),
        acceptance=fields.get("acceptance", ""),
        docs_note=fields.get("docs", ""),
    )
    atomic_write(REPO_ROOT / candidate, md)
    return candidate


def insert_line_into_roadmap(area: str, section_query: str, new_line: str) -> None:
    rm_path = REPO_ROOT / AREAS[area]["roadmap"]
    lines = rm_path.read_text(encoding="utf-8").splitlines()

    # Ищем границы ## Бэклог
    backlog_start = -1
    backlog_end = len(lines)
    for i, ln in enumerate(lines):
        if re.match(r"^##\s+Бэклог\s*$", ln):
            backlog_start = i
            continue
        if backlog_start != -1 and i > backlog_start and re.match(r"^##\s+", ln):
            backlog_end = i
            break

    if backlog_start == -1:
        lines.extend(["", "## Бэклог", "", f"### {AREAS[area]['wish_hint']}", "", new_line])
        atomic_write(rm_path, "\n".join(lines))
        return

    # Находим целевую подсекцию ### ...
    sec_start = -1
    sec_end = backlog_end
    q_low = (section_query or AREAS[area]["wish_hint"]).strip().lower()
    sections_found: list[tuple[int, int, str]] = []
    cur_s: tuple[int, str] | None = None
    for i in range(backlog_start + 1, backlog_end):
        m3 = re.match(r"^###\s+(.+?)\s*$", lines[i])
        if m3:
            if cur_s is not None:
                sections_found.append((cur_s[0], i, cur_s[1]))
            cur_s = (i, m3.group(1))
    if cur_s is not None:
        sections_found.append((cur_s[0], backlog_end, cur_s[1]))

    for s_idx, e_idx, s_title in sections_found:
        if s_title.lower() == q_low or q_low in s_title.lower():
            sec_start, sec_end = s_idx, e_idx
            break

    if sec_start == -1:
        # Создаём подсекцию в конце Бэклога
        sec_title = section_query.strip() or AREAS[area]["wish_hint"]
        ins_at = backlog_end
        while ins_at > backlog_start + 1 and lines[ins_at - 1].strip() == "":
            ins_at -= 1
        block = ["", f"### {sec_title}", "", new_line, ""]
        lines[ins_at:ins_at] = block
        atomic_write(rm_path, "\n".join(lines))
        return

    # Вставляем после последнего элемента списка в выбранной подсекции (или сразу после заголовка)
    last_item_idx = -1
    for i in range(sec_start + 1, sec_end):
        if ITEM_RE.match(lines[i]):
            last_item_idx = i

    if last_item_idx != -1:
        lines.insert(last_item_idx + 1, new_line)
    else:
        ins_at = sec_start + 1
        if ins_at < sec_end and lines[ins_at].strip() == "":
            lines.insert(ins_at + 1, new_line)
        else:
            lines.insert(ins_at, "")
            lines.insert(ins_at + 1, new_line)

    atomic_write(rm_path, "\n".join(lines))


def find_item(item_id: str) -> dict[str, object] | None:
    for area in AREAS:
        parsed = parse_roadmap(area)
        for it in parsed["items"]:
            if it["id"] == item_id:
                return it
    return None


def create_item(payload: dict[str, object]) -> dict[str, object]:
    area = str(payload.get("area") or "FM").upper()
    if area not in AREAS:
        raise ValueError(f"Неизвестная область: {area} (ожидается FM, F3 или F4)")
    title = str(payload.get("title") or "").strip()
    if not title:
        raise ValueError("Заголовок задачи/хотелки не может быть пустым")
    status = str(payload.get("status") or " ")
    if status not in VALID_STATUSES:
        status = " "
    kind = str(payload.get("kind") or "").strip().lower()
    if kind not in VALID_KINDS:
        kind = ""
    section = str(payload.get("section") or AREAS[area]["wish_hint"]).strip()
    want_card = bool(payload.get("create_card", False))

    item_id = next_area_id(area)
    card_rel: str | None = None
    if want_card:
        card_fields = payload.get("card_fields") if isinstance(payload.get("card_fields"), dict) else {}
        card_rel = create_unique_card_file(item_id, area, title, status=status, fields=card_fields)

    line = format_item_line(status=status, item_id=item_id, kind=kind, title=title, card=card_rel)
    insert_line_into_roadmap(area, section, line)
    created = find_item(item_id)
    if not created:
        raise RuntimeError(f"Не удалось перечитать созданный пункт {item_id}")
    return created


def update_item(item_id: str, payload: dict[str, object]) -> dict[str, object]:
    cur = find_item(item_id)
    if not cur:
        raise KeyError(f"Пункт {item_id} не найден в roadmap")

    old_area = str(cur["area"])
    rm_path = REPO_ROOT / str(cur["roadmap"])
    lines = rm_path.read_text(encoding="utf-8").splitlines()
    line_idx = int(cur["line"]) - 1
    if not (0 <= line_idx < len(lines)):
        raise RuntimeError(f"Сместился номер строки для {item_id}")

    new_status = str(payload.get("status", cur["status"]))
    if new_status not in VALID_STATUSES:
        raise ValueError(f"Недопустимый статус: {new_status}")
    new_kind = str(payload.get("kind", cur["kind"])).strip().lower()
    if new_kind not in VALID_KINDS:
        new_kind = ""
    new_title = str(payload.get("title", cur["title"])).strip()
    if not new_title:
        raise ValueError("Заголовок не может быть пустым")
    new_section = str(payload.get("section", cur["section"])).strip()
    target_area = str(payload.get("area", old_area)).upper()
    if target_area not in AREAS:
        raise ValueError(f"Неизвестная область: {target_area}")

    card_rel = str(cur["card"]) if cur.get("card") else None

    # Создать карточку по запросу, если её ещё не было
    if payload.get("ensure_card") and not card_rel:
        card_fields = payload.get("card_fields") if isinstance(payload.get("card_fields"), dict) else {}
        effective_id = item_id if target_area == old_area and cur["numbered"] else next_area_id(target_area)
        card_rel = create_unique_card_file(effective_id, target_area, new_title, status=new_status, fields=card_fields)

    # Обновить содержимое карточки, если передан card_raw
    if card_rel and isinstance(payload.get("card_raw"), str):
        atomic_write(REPO_ROOT / card_rel, str(payload["card_raw"]))

    # Удалить закрытую карточку по правилу AGENTS.md §3, если попросили archive_card
    if payload.get("archive_card") and card_rel:
        cp = REPO_ROOT / card_rel
        if cp.is_file():
            cp.unlink()
        card_rel = None

    effective_id = str(cur["id"]) if cur["numbered"] else next_area_id(target_area)
    if target_area != old_area:
        effective_id = next_area_id(target_area)
        # Удаляем строку из старого roadmap и переносим в новый с новым префиксом области
        del lines[line_idx]
        atomic_write(rm_path, "\n".join(lines))
        new_line = format_item_line(new_status, effective_id, new_kind, new_title, card_rel)
        target_sec = new_section if new_section != cur["section"] else AREAS[target_area]["wish_hint"]
        insert_line_into_roadmap(target_area, target_sec, new_line)
    elif new_section != cur["section"]:
        del lines[line_idx]
        atomic_write(rm_path, "\n".join(lines))
        new_line = format_item_line(new_status, effective_id, new_kind, new_title, card_rel)
        insert_line_into_roadmap(old_area, new_section, new_line)
    else:
        im = ITEM_RE.match(lines[line_idx])
        indent = im.group("indent") if im else ""
        lines[line_idx] = format_item_line(new_status, effective_id, new_kind, new_title, card_rel, indent=indent)
        atomic_write(rm_path, "\n".join(lines))

    if card_rel:
        sync_card_header_and_status(card_rel, effective_id, new_status, title=new_title)

    updated = find_item(effective_id)
    if not updated:
        raise RuntimeError(f"Не удалось перечитать обновлённый пункт {effective_id}")
    return updated


def delete_item(item_id: str, delete_card: bool = False) -> dict[str, object]:
    cur = find_item(item_id)
    if not cur:
        raise KeyError(f"Пункт {item_id} не найден")
    rm_path = REPO_ROOT / str(cur["roadmap"])
    lines = rm_path.read_text(encoding="utf-8").splitlines()
    idx = int(cur["line"]) - 1
    if 0 <= idx < len(lines):
        del lines[idx]
        atomic_write(rm_path, "\n".join(lines))
    if delete_card and cur.get("card"):
        cp = REPO_ROOT / str(cur["card"])
        if cp.is_file():
            cp.unlink()
    return {"deleted": item_id}


def number_all_unnumbered() -> dict[str, object]:
    assigned: list[str] = []
    for area, meta in AREAS.items():
        rm_path = REPO_ROOT / meta["roadmap"]
        if not rm_path.is_file():
            continue
        lines = rm_path.read_text(encoding="utf-8").splitlines()
        h2 = ""
        in_fence = False
        changed = False
        next_num = highest_id_number(area) + 1
        for idx, raw in enumerate(lines):
            if raw.strip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            m2 = re.match(r"^##\s+(.+?)\s*$", raw)
            if m2:
                h2 = m2.group(1)
                continue
            if h2 != "Бэклог":
                continue
            im = ITEM_RE.match(raw)
            if im and not im.group("id"):
                new_id = f"{area}-{next_num:02d}"
                next_num += 1
                body = im.group("body")
                card = None
                cm = CARD_TAIL_RE.search(body)
                if cm:
                    card = cm.group(1)
                    body = body[: cm.start()].strip()
                lines[idx] = format_item_line(
                    im.group("status"),
                    new_id,
                    im.group("kind") or "",
                    body,
                    card,
                    indent=im.group("indent"),
                )
                if card:
                    sync_card_header_and_status(card, new_id, im.group("status"), title=body)
                assigned.append(new_id)
                changed = True
        if changed:
            atomic_write(rm_path, "\n".join(lines))
    return {"assigned": assigned}


def attach_unlinked_card(card_rel: str, area: str, section: str = "") -> dict[str, object]:
    area = area.upper()
    if area not in AREAS:
        raise ValueError(f"Неизвестная область: {area}")
    summary = parse_card_summary(card_rel)
    if not summary:
        raise FileNotFoundError(f"Карточка не найдена: {card_rel}")
    raw_title = re.sub(r"^Карточка(?:\s+(?:FM|F3|F4)-\d+)?:\s*", "", str(summary["title"])).strip()
    status = str(summary["status"]) if str(summary["status"]) in VALID_STATUSES else " "
    item_id = next_area_id(area)
    line = format_item_line(status=status, item_id=item_id, kind="", title=raw_title, card=card_rel)
    insert_line_into_roadmap(area, section or AREAS[area]["wish_hint"], line)
    sync_card_header_and_status(card_rel, item_id, status, title=raw_title)
    created = find_item(item_id)
    if not created:
        raise RuntimeError(f"Не удалось перечитать привязанную карточку {item_id}")
    return created


def collect_docs_and_health(parsed_areas: dict[str, dict[str, object]]) -> tuple[list[dict[str, object]], list[dict[str, str]], dict[str, object]]:
    docs_list: list[dict[str, object]] = []
    warnings: list[str] = []

    def add_doc(rel: str, group: str) -> None:
        p = REPO_ROOT / rel
        if not p.is_file():
            return
        text = p.read_text(encoding="utf-8")
        line_count = len(text.splitlines())
        first_h1 = next(
            (ln[2:].strip() for ln in text.splitlines() if ln.startswith("# ")),
            pathlib.Path(rel).name,
        )
        limit = PROCESS_LINE_LIMIT if rel in PROCESS_DOCS else None
        over = bool(limit and line_count > limit)
        if over:
            warnings.append(f"{rel}: {line_count} строк (лимит процессного документа docs.rs — {limit})")
        docs_list.append({
            "path": rel,
            "name": pathlib.Path(rel).name,
            "title": first_h1,
            "group": group,
            "lines": line_count,
            "limit": limit,
            "over_limit": over,
        })

    for meta in AREAS.values():
        add_doc(meta["roadmap"], "roadmap")

    add_doc("AGENTS.md", "process")
    for p in sorted((REPO_ROOT / "docs").glob("*.md")):
        rel = p.relative_to(REPO_ROOT).as_posix()
        add_doc(rel, "process" if rel in PROCESS_DOCS else "reference")

    docs_tasks_dir = REPO_ROOT / "docs" / "tasks"
    if docs_tasks_dir.is_dir():
        for p in sorted(docs_tasks_dir.iterdir()):
            if p.is_file():
                rel = p.relative_to(REPO_ROOT).as_posix()
                if rel not in {"docs/tasks/_TEMPLATE.md", "docs/tasks/decided.md"}:
                    warnings.append(f"Посторонний файл в docs/tasks/: {rel} (сломает docs.rs)")
                elif p.suffix == ".md":
                    add_doc(rel, "process")

    linked_cards: dict[str, str] = {}
    for area_data in parsed_areas.values():
        for it in area_data["items"]:
            if not it["numbered"]:
                warnings.append(f"{it['roadmap']}:{it['line']} — пункт без номера ({it['title'][:45]}…)")
            card = it.get("card")
            if card:
                linked_cards[str(card)] = str(it["id"])
                if not it.get("card_exists"):
                    warnings.append(f"{it['id']} ссылается на отсутствующую карточку `{card}`")
                else:
                    cinfo = it.get("card_info") or {}
                    if cinfo.get("status") != it["status"]:
                        warnings.append(
                            f"Рассинхрон статуса у {it['id']}: roadmap [{it['status']}] ≠ `{card}` [{cinfo.get('status')}]"
                        )

    unlinked_cards: list[dict[str, str]] = []
    tasks_dir = REPO_ROOT / "tasks"
    if tasks_dir.is_dir():
        for p in sorted(tasks_dir.glob("*.md")):
            rel = p.relative_to(REPO_ROOT).as_posix()
            add_doc(rel, "tasks")
            if rel not in linked_cards:
                csum = parse_card_summary(rel) or {}
                unlinked_cards.append({
                    "path": rel,
                    "title": str(csum.get("title") or rel),
                    "status": str(csum.get("status") or " "),
                })
                warnings.append(f"Карточка `{rel}` не привязана ни к одному roadmap")

    health = {
        "ok": len(warnings) == 0,
        "warnings": warnings,
        "process_limit": PROCESS_LINE_LIMIT,
    }
    return docs_list, unlinked_cards, health


def build_full_state() -> dict[str, object]:
    parsed_areas = {code: parse_roadmap(code) for code in AREAS}
    docs_list, unlinked_cards, health = collect_docs_and_health(parsed_areas)
    return {
        "repo": REPO_ROOT.name,
        "areas": parsed_areas,
        "docs": docs_list,
        "unlinked_cards": unlinked_cards,
        "health": health,
    }


class BoardHandler(BaseHTTPRequestHandler):
    server_version = "TNBoard/1.0"

    def log_message(self, fmt: str, *args: object) -> None:
        sys.stderr.write(f"[board] {self.address_string()} - {fmt % args}\n")

    def _send_json(self, status: int, data: object) -> None:
        raw = json.dumps(data, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, PATCH, PUT, DELETE, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.end_headers()
        self.wfile.write(raw)

    def _send_html(self, content: bytes) -> None:
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(content)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(content)

    def _read_json(self) -> dict[str, object]:
        length = int(self.headers.get("Content-Length") or 0)
        if length <= 0:
            return {}
        raw = self.rfile.read(length).decode("utf-8")
        data = json.loads(raw)
        if not isinstance(data, dict):
            raise ValueError("Ожидался JSON-объект")
        return data

    def do_OPTIONS(self) -> None:  # noqa: N802
        self._send_json(HTTPStatus.OK, {"ok": True})

    def do_HEAD(self) -> None:  # noqa: N802
        self.send_response(HTTPStatus.OK)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        route = parsed.path
        qs = urllib.parse.parse_qs(parsed.query)

        try:
            if route == "/favicon.ico":
                self.send_response(HTTPStatus.NO_CONTENT)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return

            if route in {"/", "/index.html", "/board.html"}:
                if not HTML_FILE.is_file():
                    msg = f"<h1>Не найден {html_mod.escape(str(HTML_FILE))}</h1>".encode("utf-8")
                    self._send_html(msg)
                    return
                self._send_html(HTML_FILE.read_bytes())
                return

            if route == "/api/state":
                self._send_json(HTTPStatus.OK, build_full_state())
                return

            if route == "/api/doc":
                rel = (qs.get("path") or [""])[0]
                target = safe_rel_doc(rel)
                if not target.is_file():
                    self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Файл не найден: {rel}"})
                    return
                norm_rel = target.relative_to(REPO_ROOT).as_posix()
                content = target.read_text(encoding="utf-8")
                lines = len(content.splitlines())
                limit = PROCESS_LINE_LIMIT if norm_rel in PROCESS_DOCS else None
                self._send_json(HTTPStatus.OK, {
                    "path": norm_rel,
                    "content": content,
                    "lines": lines,
                    "limit": limit,
                    "over_limit": bool(limit and lines > limit),
                    "headings": extract_headings(content),
                })
                return

            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Неизвестный маршрут: {route}"})
        except Exception as exc:  # noqa: BLE001
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})

    def do_POST(self) -> None:  # noqa: N802
        route = urllib.parse.urlparse(self.path).path
        try:
            payload = self._read_json()
            if route == "/api/items":
                item = create_item(payload)
                self._send_json(HTTPStatus.CREATED, {"item": item, "state": build_full_state()})
                return
            if route == "/api/items/number-all":
                res = number_all_unnumbered()
                self._send_json(HTTPStatus.OK, {**res, "state": build_full_state()})
                return
            if route == "/api/cards/attach":
                card_rel = str(payload.get("card") or "")
                area = str(payload.get("area") or "FM")
                section = str(payload.get("section") or "")
                item = attach_unlinked_card(card_rel, area, section)
                self._send_json(HTTPStatus.OK, {"item": item, "state": build_full_state()})
                return
            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Неизвестный маршрут: {route}"})
        except Exception as exc:  # noqa: BLE001
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})

    def do_PATCH(self) -> None:  # noqa: N802
        route = urllib.parse.urlparse(self.path).path
        try:
            if route.startswith("/api/items/"):
                item_id = urllib.parse.unquote(route[len("/api/items/"):])
                payload = self._read_json()
                item = update_item(item_id, payload)
                self._send_json(HTTPStatus.OK, {"item": item, "state": build_full_state()})
                return
            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Неизвестный маршрут: {route}"})
        except KeyError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except Exception as exc:  # noqa: BLE001
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})

    def do_PUT(self) -> None:  # noqa: N802
        route = urllib.parse.urlparse(self.path).path
        try:
            if route == "/api/doc":
                payload = self._read_json()
                rel = str(payload.get("path") or "")
                content = str(payload.get("content") or "")
                allow_over = bool(payload.get("allow_over_limit", False))
                target = safe_rel_doc(rel)
                norm_rel = target.relative_to(REPO_ROOT).as_posix()
                normalized = content if content.endswith("\n") or not content else content + "\n"
                line_count = len(normalized.splitlines())
                if norm_rel in PROCESS_DOCS and line_count > PROCESS_LINE_LIMIT and not allow_over:
                    raise ValueError(
                        f"В процессном документе {norm_rel} получилось {line_count} строк "
                        f"при лимите {PROCESS_LINE_LIMIT} (тест docs.rs покраснеет). Сократите текст или подтвердите принудительную запись."
                    )
                atomic_write(target, normalized)
                self._send_json(HTTPStatus.OK, {
                    "path": norm_rel,
                    "lines": line_count,
                    "limit": PROCESS_LINE_LIMIT if norm_rel in PROCESS_DOCS else None,
                    "headings": extract_headings(normalized),
                    "state": build_full_state(),
                })
                return
            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Неизвестный маршрут: {route}"})
        except Exception as exc:  # noqa: BLE001
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})

    def do_DELETE(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        route = parsed.path
        qs = urllib.parse.parse_qs(parsed.query)
        try:
            if route.startswith("/api/items/"):
                item_id = urllib.parse.unquote(route[len("/api/items/"):])
                del_card = (qs.get("delete_card") or ["0"])[0] in {"1", "true"}
                res = delete_item(item_id, delete_card=del_card)
                self._send_json(HTTPStatus.OK, {**res, "state": build_full_state()})
                return
            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Неизвестный маршрут: {route}"})
        except KeyError as exc:
            self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
        except Exception as exc:  # noqa: BLE001
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})


def bind_server(host: str, port: int, tries: int = 10) -> tuple[ThreadingHTTPServer, int]:
    """Слушает порт; если он занят — берёт следующий, а не падает трейсбеком."""
    last: OSError | None = None
    for candidate in range(port, port + tries):
        try:
            return ThreadingHTTPServer((host, candidate), BoardHandler), candidate
        except OSError as exc:
            if exc.errno not in {errno.EADDRINUSE, errno.EACCES}:
                raise
            last = exc
            print(f"Порт {candidate} занят — пробую {candidate + 1}", flush=True)
    raise SystemExit(f"Не удалось занять ни один порт из {port}..{port + tries - 1}: {last}")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Локальная веб-панель задач и документации Total Navigator",
        epilog="Клавиши в панели: Ctrl+K — палитра, / — поиск, s — статус, u — промпт, ? — справка.",
    )
    parser.add_argument("--host", default="127.0.0.1", help="Адрес прослушивания (по умолчанию 127.0.0.1)")
    parser.add_argument("--port", type=int, default=8787, help="TCP-порт; занят — возьмёт следующий (по умолчанию 8787)")
    parser.add_argument("--open", action="store_true", help="Открыть панель в браузере после старта")
    args = parser.parse_args()

    httpd, port = bind_server(args.host, args.port)
    shown_host = "127.0.0.1" if args.host == "0.0.0.0" else args.host
    url = f"http://{shown_host}:{port}/"
    print(f"Total Navigator — панель задач и документации: {url}", flush=True)
    print(f"Корень репозитория: {REPO_ROOT}", flush=True)
    print("Ctrl+K — палитра, / — поиск, ? — справка. Ctrl+C — остановить.", flush=True)

    if args.open:
        threading.Timer(0.25, lambda: webbrowser.open(url)).start()

    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        print("\nОстановлено.", flush=True)
    finally:
        httpd.server_close()


if __name__ == "__main__":
    main()
