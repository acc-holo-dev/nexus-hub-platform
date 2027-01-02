"""Приёмка гостевой поддержки, почты и переписки на нативной PostgreSQL."""
import os
import subprocess
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from native_accounts import (ROOT, WINDOWS, Client, NativePostgres, csrf, form_value,
                             free_port, login, register, site)

FORM = "/support"
VERIFY = "/support/verify"
PENDING = "/support/pending"
QUEUE = "/admin/support"


def exercise(base, pg, worker):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_PAYMENTS="off",
               NEXUS_ANTIVIRUS_POLICY="local-structural")
    visitor, staff, other, stranger, wrong_browser = (Client(port) for _ in range(5))
    address = "Guest@example.test"
    subject = "Переписка только для участников"
    message = "Конфиденциальное описание <b>текст</b>."

    def mailbox_links():
        return {p.read_text(encoding="utf-8").splitlines()[-1] for p in mail.glob("support-*.txt")}

    def link_since(previous):
        links = mailbox_links() - previous
        assert len(links) == 1
        (url,) = links
        parsed = urlsplit(url)
        assert parsed.netloc == f"127.0.0.1:{port}" and parsed.path == VERIFY
        return parsed.path + "?" + parsed.query

    def confirm_form(client, link):
        markup = client.get(link)
        return dict(csrf=form_value(markup, "csrf"), token=form_value(markup, "token"))

    def send(client, email=address, expected=303):
        return client.post("/support/tickets", dict(csrf=csrf(client, FORM), email=email,
                           subject=subject, body=message), expected)

    with site(port, env, base / "app.log"):
        for account, name in ((staff, "agent"), (other, "other")):
            register(account, name, mail)
            login(account, name)
        pg.sql("INSERT INTO ops.support_agents SELECT account_id FROM people.usernames WHERE key='agent'")
        send(visitor, "invalid-address", 422)
        visitor.post("/support/tickets", dict(csrf="bad", email=address, subject=subject, body=message), 403)
        assert not mailbox_links()
        assert send(visitor) == PENDING
        link = link_since(set())
        assert subject not in staff.get(QUEUE)
        assert "Обращений пока нет" in staff.get(QUEUE)
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"0"
        assert pg.sql("SELECT count(*) FROM people.accounts") == b"2"
        assert all(subject not in p.read_text(encoding="utf-8") for p in mail.glob("support-*.txt"))
        # GET не активирует ссылку. Два POST дают только одно обращение.
        forms = [confirm_form(c, link) for c in (visitor, wrong_browser)]
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"0"
        visitor.post(VERIFY, dict(forms[0], csrf="bad"), 403)
        with ThreadPoolExecutor(2) as threads:
            results = list(threads.map(lambda pair: pair[0].post(VERIFY, pair[1], (303,422)),
                                       zip((visitor, wrong_browser), forms)))
        assert sum(path is not None for path in results) == 1
        visitor, wrong_browser = (visitor, wrong_browser) if results[0] else (wrong_browser, visitor)
        path = next(x for x in results if x is not None)
        number = path.rsplit("/", 1)[-1]
        admin = QUEUE + "/" + number
        assert path.startswith("/support/tickets/")
        assert pg.sql("SELECT count(*) FROM ops.tickets WHERE requester IS NULL") == b"1"
        assert pg.sql("SELECT count(*) FROM ops.ticket_guest_access WHERE proof IS NULL AND pending_body IS NULL") == b"1"
        assert "Конфиденциальное описание" in visitor.get(path)
        assert "<b>текст</b>" not in visitor.get(path)
        for client in (stranger, wrong_browser, staff, other):
            client.get(path, 404)
        wrong_browser.post(VERIFY, confirm_form(wrong_browser, link), 422)
        assert subject not in staff.get(QUEUE) and "Взять в работу" in staff.get(QUEUE)
        staff.get(admin, 404)
        staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
        assert subject in staff.get(admin)
        other.get(admin, 404)
        stranger.post(path + "/reply", dict(csrf="bad", body="Чужой ответ"), 404)
        visitor.post(path + "/reply", dict(csrf="bad", body="Чужой ответ"), 403)
        visitor.post(path + "/reply", dict(csrf=csrf(visitor, path), body="Уточнение гостя."))
        staff.post(admin + "/reply", dict(csrf=csrf(staff, admin), body="Ответ службы поддержки."))
        assert "Ответ службы поддержки" in visitor.get(path)
        assert address.lower() not in staff.get(admin).lower()

        # Ссылка восстановления выдаётся только для правильной пары.
        previous = mailbox_links()
        proof = csrf(stranger, "/support/access")
        assert stranger.post("/support/access", dict(csrf=proof, number=number, email="wrong@example.test")) == PENDING
        assert stranger.post("/support/access", dict(csrf=proof, number=str(uuid.uuid4()), email="unknown@example.test")) == PENDING
        assert mailbox_links() == previous
        assert stranger.post("/support/access", dict(csrf=proof, number=number, email=address.lower())) == PENDING
        recovery = link_since(previous)
        assert stranger.post(VERIFY, confirm_form(stranger, recovery)) == path
        visitor.get(path, 404)
        assert "Уточнение гостя" in stranger.get(path)
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"1"
        last_reply = csrf(stranger, path)
        staff.post(admin + "/close", dict(csrf=csrf(staff, admin)))
        stranger.post(path + "/reply", dict(csrf=last_reply, body="Поздний ответ."), 409)
        assert "Обращение закрыто" in stranger.get(path)

        # Истечение токена и квота учитывают варианты регистра адреса.
        previous = mailbox_links()
        assert send(wrong_browser, "expired@example.test") == PENDING
        expired = link_since(previous)
        pg.sql("UPDATE ops.ticket_guest_access SET proof_expires=now()-interval '1 second' WHERE ticket_id IS NULL")
        wrong_browser.post(VERIFY, confirm_form(wrong_browser, expired), 422)
        assert send(visitor, address.upper()) == PENDING
        send(visitor, address, 429)
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"1"
        pg.sql("UPDATE ops.ticket_guest_access SET session_expires=now()-interval '1 second' WHERE ticket_id IS NOT NULL")
        stranger.get(path, 404)
        pg.sql("UPDATE ops.ticket_guest_attempts SET created_at=now()-interval '2 hours'")
        previous = mailbox_links()
        assert stranger.post("/support/access", dict(csrf=proof, number=number, email=address)) == PENDING
        assert stranger.post(VERIFY, confirm_form(stranger, link_since(previous))) == path

    pg.stop()
    pg.start()
    with site(port, env, base / "restarted.log"):
        assert "Обращение закрыто" in stranger.get(path)
        assert "Уточнение гостя" in staff.get(admin)
        visitor.get(path, 404)
        assert pg.sql("SELECT count(*) FROM ops.ticket_entries") == b"3"
    pg.sql("ALTER TABLE ops.ticket_guest_access RENAME COLUMN proof TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.ticket_guest_access RENAME COLUMN obsolete TO proof")
    print("PASS guest email proof, concurrent confirmation, private replies, recovery, quota and restart", flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass PostgreSQL bin directory")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
    if not target.is_absolute():
        target = ROOT / "source" / target
    worker = target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    with TemporaryDirectory(prefix="nexus-guest-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            exercise(base, pg, worker)
        finally:
            pg.stop()
