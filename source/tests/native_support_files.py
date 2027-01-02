"""Приёмка закрытых вложений P27 через HTTP на нативной PostgreSQL."""
import os
import re
import struct
import subprocess
import sys
import zlib
from http.client import HTTPConnection
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit
from uuid import uuid4

from native_accounts import (ROOT, WINDOWS, Client, NativePostgres, csrf, form_value,
                             free_port, login, register, site)

CABINET = "/cabinet/tickets"
QUEUE = "/admin/support"
TEXT = "Фрагмент журнала: загрузка завершена.\n".encode()


def png():
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\0\x31\x82\x99")) + chunk(b"IEND", b""))


def request(client, method, path, status, data=None, headers=None):
    headers = dict(headers or {})
    headers["Cookie"] = "; ".join(f"{key}={value}" for key, value in client.cookies.items())
    connection = HTTPConnection("127.0.0.1", client.port, timeout=15)
    try:
        connection.request(method, path, data, headers)
        res = connection.getresponse()
        body = res.read()
        assert res.status == status, (method, urlsplit(path).path, res.status, status)
        assert res.getheader("Cache-Control") == "no-store"
        return dict(res.getheaders()), body
    finally:
        connection.close()


def attach(client, path, proof, files, status=303, message="Ответ с вложением."):
    boundary = uuid4().hex
    parts = []
    for key, value in (("csrf", proof), ("body", message)):
        parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="{key}"\r\n\r\n{value}\r\n'.encode())
    for name, content in files:
        parts.append(f'--{boundary}\r\nContent-Disposition: form-data; name="files"; filename="{name}"\r\n'
                     'Content-Type: application/octet-stream\r\n\r\n'.encode() + content + b"\r\n")
    parts.append(f"--{boundary}--\r\n".encode())
    return request(client, "POST", path + "/reply", status, b"".join(parts),
                   {"Content-Type": f"multipart/form-data; boundary={boundary}"})


def file_paths(markup):
    return re.findall(r'href="([^"]+/files/[a-f0-9-]+)"', markup)


def exercise(base, pg, worker):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_PAYMENTS="off",
               NEXUS_ANTIVIRUS_POLICY="local-structural")
    author, staff, other, guest, outsider = (Client(port) for _ in range(5))
    with site(port, env, base / "app.log"):
        for account, name in ((author, "author"), (staff, "agent"), (other, "other")):
            register(account, name, mail)
            login(account, name)
        pg.sql("INSERT INTO ops.support_agents SELECT account_id FROM people.usernames WHERE key='agent'")
        draft = dict(csrf=csrf(author, CABINET), subject="Проверка вложений", body="Начальное сообщение.")
        ticket = author.post(CABINET, draft)
        second = author.post(CABINET, dict(draft, subject="Другое обращение"))
        number = ticket.rsplit("/", 1)[1]
        admin = QUEUE + "/" + number
        proof = csrf(author, ticket)
        attach(author, ticket, proof, [("log.txt", TEXT), ("screen.png", png())])
        paths = file_paths(author.get(ticket))
        assert len(paths) == 2 and "screen.jpg" in author.get(ticket)
        headers, body = request(author, "GET", paths[0], 200)
        assert body == TEXT and headers["content-type"] == "application/octet-stream"
        assert headers["content-disposition"].startswith("attachment;") and "filename*=UTF-8''" in headers["content-disposition"]
        assert headers["x-content-type-options"] == "nosniff"
        assert request(author, "GET", paths[1], 200)[1].startswith(b"\xff\xd8")
        request(other, "GET", paths[0], 404)
        request(outsider, "GET", paths[0], 303)
        request(author, "GET", second + "/files/" + paths[0].rsplit("/", 1)[1], 404)
        staff_file = paths[0].replace(ticket, admin, 1)
        request(staff, "GET", staff_file, 404)
        counts = "SELECT (SELECT count(*) FROM ops.ticket_entries),(SELECT count(*) FROM ops.ticket_attachments)"
        before = pg.sql(counts)
        attach(author, ticket, "invalid", [("log.txt", TEXT)], 403)
        attach(author, ticket, proof, [("normal.txt", TEXT), ("invalid.png", TEXT)], 422)
        attach(author, ticket, proof, [("file.svg", b"text")], 422)
        attach(author, ticket, proof, [("large.txt", b"a" * (1024 * 1024 + 1))], 413)
        attach(author, ticket, proof, [("log.txt", TEXT)] * 4, 409)
        assert pg.sql(counts) == before

        staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
        assert request(staff, "GET", staff_file, 200)[1] == TEXT
        staff_proof = csrf(staff, admin)
        attach(staff, admin, staff_proof, [("notes.log", TEXT)])
        assert "notes.log" in author.get(ticket)
        staff.post(admin + "/close", dict(csrf=staff_proof))
        attach(staff, admin, staff_proof, [("late.txt", TEXT)], 409)
        request(author, "GET", paths[0], 200)

        assert guest.post("/support/tickets", dict(csrf=csrf(guest, "/support"), email="guest@example.test",
                          subject="Гостевой файл", body="Описание обращения.")) == "/support/pending"
        (mail_item,) = mail.glob("support-*.txt")
        link = urlsplit(mail_item.read_text(encoding="utf-8").splitlines()[-1])
        verify = guest.get(link.path + "?" + link.query)
        guest_path = guest.post(link.path, dict(csrf=form_value(verify, "csrf"), token=form_value(verify, "token")))
        guest_proof = csrf(guest, guest_path)
        attach(guest, guest_path, guest_proof, [("guest.txt", TEXT)])
        (guest_file,) = file_paths(guest.get(guest_path))
        request(guest, "GET", guest_file, 200)
        request(other, "GET", guest_file, 404)
        request(guest, "GET", guest_path + "/files/" + paths[0].rsplit("/", 1)[1], 404)
        attach(outsider, guest_path, guest_proof, [("no.txt", TEXT)], 404)
        for _ in range(6):
            attach(guest, guest_path, guest_proof, [("repeat.txt", TEXT)] * 3)
        before = pg.sql(counts)
        attach(guest, guest_path, guest_proof, [("repeat.txt", TEXT)] * 2, 409)
        assert pg.sql(counts) == before
        pg.sql("UPDATE ops.ticket_guest_access SET session_expires=now()-interval '1 second'")
        request(guest, "GET", guest_file, 404)
        pg.sql("DELETE FROM ops.support_agents")
        request(staff, "GET", staff_file, 404)

    pg.stop()
    pg.start()
    with site(port, env, base / "restart.log"):
        assert request(author, "GET", paths[0], 200)[1] == TEXT
        assert request(author, "GET", paths[1], 200)[1].startswith(b"\xff\xd8")
        request(guest, "GET", guest_file, 404)
    pg.sql("ALTER TABLE ops.ticket_attachments RENAME COLUMN content TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.ticket_attachments RENAME COLUMN obsolete TO content")
    print("PASS support attachments, normalization, atomic quotas, scoped downloads and restart", flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass PostgreSQL bin directory")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
    if not target.is_absolute():
        target = ROOT / "source" / target
    worker = target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    with TemporaryDirectory(prefix="nexus-support-files-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            exercise(base, pg, worker)
        finally:
            pg.stop()
