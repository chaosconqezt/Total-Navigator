#!/usr/bin/env python3
"""Дерево карточек: тонкий сервер над файлами `tasks/*.md`.

Источник истины — сама карточка: между заголовком и телом лежит одна строка метаданных, а всё
остальное (статус, приёмка, адреса) — обычный текст в теле. Сервер ничего не держит в памяти между
запросами и ничего не выводит из себя: прочитал файл → отдал, получил правку → записал атомарно.

    python3 scripts/cards.py            # http://127.0.0.1:8777

Зависимостей нет: только стандартная библиотека. Без GUI здесь только две вещи, которые правит
человек, — поля метаданных и текст; никаких галок и чек-листов интерфейс не изобретает.
"""

from __future__ import annotations

import json
import os
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parent.parent
TASKS = ROOT / "tasks"
ARCHIVE = ROOT / "archive"
ASSETS = Path(__file__).resolve().parent / "cards"

META_FIELDS = ["Вид", "Тема", "Приоритет", "Ждёт", "Вместе с"]
KINDS = ["правка", "фича", "идея", "долг"]
PRIORITIES = ["P0", "P1", "P2", "P3"]


# ---------------------------------------------------------------- чтение карточек

def themes() -> list[str]:
    """Темы — из `tasks/ТЕМЫ.md`: список тем правится там, а не в коде."""
    path = TASKS / "ТЕМЫ.md"
    if not path.exists():
        return []
    found = []
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.match(r"\|\s*`([^`]+)`\s*\|", line)
        if match:
            found.append(match.group(1))
    return found


def card_id(title: str) -> str | None:
    match = re.match(r"#\s+Карточка\s+([A-Za-z0-9\-]+)", title)
    return match.group(1) if match else None


def parse_card(path: Path) -> dict:
    text = path.read_text(encoding="utf-8")
    lines = text.split("\n")
    title = lines[0].strip()
    meta_at = next((i for i, line in enumerate(lines) if line.startswith("**Вид:**")), None)
    meta: dict[str, str] = {}
    if meta_at is not None:
        for part in re.split(r"\s{2,}(?=\*\*)", lines[meta_at]):
            match = re.match(r"\*\*(.+?):\*\*\s*(.*)$", part.strip())
            if match:
                meta[match.group(1)] = match.group(2).strip()
    body = "\n".join(lines[meta_at + 1:]) if meta_at is not None else "\n".join(lines[1:])
    status = " "
    for line in lines:
        match = re.match(r"\*\*Статус:\*\*\s*\[(.)\]", line)
        if match:
            status = match.group(1)
            break
    deps = [d.strip() for d in meta.get("Ждёт", "—").split(",")]
    deps = [d for d in deps if d and d != "—"]
    return {
        "id": card_id(title),
        "file": path.name,
        "title": re.sub(r"^#\s+Карточка\s+[A-Za-z0-9+\- ]*:\s*", "", title),
        "heading": title,
        "kind": meta.get("Вид", ""),
        "theme": meta.get("Тема", ""),
        "priority": meta.get("Приоритет", ""),
        "deps": deps,
        "with": meta.get("Вместе с", "—"),
        "status": status,
        "body": body,
    }


def all_cards() -> list[dict]:
    cards = []
    for path in sorted(TASKS.glob("*.md")):
        if path.name == "ТЕМЫ.md":
            continue
        card = parse_card(path)
        if card["id"]:
            cards.append(card)
    closed = {c["id"] for c in cards if c["status"] == "x"}
    for card in cards:
        card["blocked_by"] = [d for d in card["deps"] if d not in closed]
        card["depends_on"] = [d for d in card["deps"] if d in closed]
        card["blocks"] = [c["id"] for c in cards if card["id"] in c["deps"]]
    return cards


def find_card(cid: str) -> Path | None:
    for path in sorted(TASKS.glob("*.md")):
        if path.name == "ТЕМЫ.md":
            continue
        if card_id(path.read_text(encoding="utf-8").split("\n", 1)[0]) == cid:
            return path
    return None


# ---------------------------------------------------------------- запись

def meta_line(meta: dict[str, str]) -> str:
    parts = [f"**{name}:** {meta.get(name, '—') or '—'}" for name in META_FIELDS]
    return "   ".join(parts)


def write_atomic(path: Path, text: str) -> None:
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(text, encoding="utf-8")
    os.replace(temporary, path)


def save_card(cid: str, meta: dict[str, str], body: str) -> dict:
    path = find_card(cid)
    if path is None:
        return {"error": f"карточка {cid} не найдена"}
    text = path.read_text(encoding="utf-8")
    lines = text.split("\n")
    title = lines[0]
    meta_at = next((i for i, line in enumerate(lines) if line.startswith("**Вид:**")), len(lines))
    rebuilt = [title, ""] + [meta_line(meta), ""] + body.lstrip("\n").split("\n")
    write_atomic(path, "\n".join(rebuilt))
    return {"ok": True, "card": parse_card(path)}


def close_card(cid: str, result: str) -> dict:
    path = find_card(cid)
    if path is None:
        return {"error": f"карточка {cid} не найдена"}
    ARCHIVE.mkdir(exist_ok=True)
    target = ARCHIVE / path.name
    if target.exists():
        target = ARCHIVE / f"{path.stem}-{cid}.md"
    os.replace(path, target)
    line = f"- _{cid}_ — {result or 'закрыто'} ({target.name})"
    return {"ok": True, "archived": target.name, "line": line}


SLUG = {
    "а": "a", "б": "b", "в": "v", "г": "g", "д": "d", "е": "e", "ё": "e", "ж": "zh", "з": "z",
    "и": "i", "й": "y", "к": "k", "л": "l", "м": "m", "н": "n", "о": "o", "п": "p", "р": "r",
    "с": "s", "т": "t", "у": "u", "ф": "f", "х": "h", "ц": "c", "ч": "ch", "ш": "sh", "щ": "sch",
    "ъ": "", "ы": "y", "ь": "", "э": "e", "ю": "yu", "я": "ya",
}


def slugify(text: str) -> str:
    lowered = "".join(SLUG.get(char, char) for char in text.lower())
    return re.sub(r"[^a-z0-9]+", "-", lowered).strip("-")[:60] or "kartochka"


def create_card(payload: dict) -> dict:
    cid = (payload.get("id") or "").strip()
    title = (payload.get("title") or "").strip()
    if not cid or not title:
        return {"error": "нужны ID и заголовок"}
    if find_card(cid) is not None:
        return {"error": f"карточка {cid} уже есть"}
    meta = {name: payload.get(name.lower(), "—") or "—" for name in META_FIELDS}
    text = "\n".join(
        [
            f"# Карточка {cid}: {title}",
            "",
            meta_line(meta),
            "",
            "**Статус:** [ ]",
            "",
            payload.get("body", "").strip() or "## Что сделать\n\n1. …\n",
            "",
        ]
    )
    path = TASKS / f"{cid.lower()}-{slugify(title)}.md"
    path.write_text(text, encoding="utf-8")
    return {"ok": True, "card": parse_card(path)}


# ---------------------------------------------------------------- сервер

class Handler(BaseHTTPRequestHandler):
    server_version = "tn-cards/1"

    def log_message(self, fmt: str, *args) -> None:  # тише в консоли
        sys.stderr.write("%s %s\n" % (self.address_string(), fmt % args))

    def _json(self, payload: dict, code: int = 200) -> None:
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def _asset(self, name: str, kind: str) -> None:
        path = ASSETS / name
        if not path.exists():
            self.send_error(404, "нет файла")
            return
        data = path.read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", f"{kind}; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def _page(self) -> None:
        """Страница одним куском: стили, скрипт и снимок карточек встроены.

        Так файл `scripts/cards/index.html` открывается и без сервера (только чтение): встроенный
        снимок рисует дерево, а попытка записи честно говорит, что нужен сервер.
        """
        data = build_page().encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self) -> None:  # noqa: N802 — имя задано stdlib
        url = urlparse(self.path)
        if url.path in ("/", "/index.html"):
            return self._page()
        if url.path == "/app.js":
            return self._asset("app.js", "text/javascript")
        if url.path == "/style.css":
            return self._asset("style.css", "text/css")
        if url.path == "/api/cards":
            return self._json(
                {
                    "cards": all_cards(),
                    "themes": themes(),
                    "kinds": KINDS,
                    "priorities": PRIORITIES,
                }
            )
        if url.path == "/api/card":
            cid = parse_qs(url.query).get("id", [""])[0]
            path = find_card(cid)
            if path is None:
                return self._json({"error": "нет такой карточки"}, 404)
            return self._json({"card": parse_card(path)})
        self.send_error(404, "нет такого адреса")

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        try:
            payload = json.loads(self.rfile.read(length) or b"{}")
        except json.JSONDecodeError:
            return self._json({"error": "не JSON"}, 400)
        url = urlparse(self.path)
        if url.path == "/api/card":
            meta = {name: str(payload.get(name) or "—") for name in META_FIELDS}
            return self._json(save_card(payload.get("id", ""), meta, payload.get("body", "")))
        if url.path == "/api/close":
            return self._json(close_card(payload.get("id", ""), payload.get("result", "")))
        if url.path == "/api/new":
            return self._json(create_card(payload))
        self.send_error(404, "нет такого адреса")


def build_page() -> str:
    """Страница одним файлом: стили, скрипт и снимок карточек встроены.

    Нужна и серверу (отдаётся на `/`), и человеку: `scripts/cards.html` открывается двойным
    щелчком и показывает то же дерево без всякого сервера — читать можно, править нет.
    """
    template = (ASSETS / "index.html").read_text(encoding="utf-8")
    style = (ASSETS / "style.css").read_text(encoding="utf-8")
    script = (ASSETS / "app.js").read_text(encoding="utf-8")
    snapshot = json.dumps(
        {"cards": all_cards(), "themes": themes(), "kinds": KINDS, "priorities": PRIORITIES},
        ensure_ascii=False,
    )
    # `</` внутри данных закрыл бы <script> — экранируем угловые скобки в JSON.
    snapshot = snapshot.replace("<", "\\u003c")
    return (
        template.replace("__STYLE__", style)
        .replace("__DATA__", snapshot)
        .replace("__APP__", script)
    )


def main() -> None:
    if "--build" in sys.argv:
        target = ROOT / "scripts" / "cards.html"
        target.write_text(build_page(), encoding="utf-8")
        print(f"собрано: {target.relative_to(ROOT)} ({len(all_cards())} карточек, только чтение)")
        return
    port = int(os.environ.get("TN_CARDS_PORT", sys.argv[1] if len(sys.argv) > 1 else 8777))
    server = ThreadingHTTPServer(("0.0.0.0", port), Handler)
    print(f"дерево карточек: http://127.0.0.1:{port}  ({len(all_cards())} карточек)")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
