"""Приёмка уведомлений P25 через HTTP и нативную PostgreSQL."""
import os
import re
import signal
import subprocess
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
from http.client import HTTPConnection
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from native_accounts import (ROOT, WINDOWS, Client, NativePostgres, csrf, form_value,
                             free_port, login, register, site)
from native_support_files import attach

INBOX = "/cabinet/notifications"
READ = INBOX + "/read"
PREFERENCES = INBOX + "/preferences"
CABINET = "/cabinet/tickets"
QUEUE = "/admin/support"


ACCOUNT_EVENTS = "/events/notifications"
LIVE_HEADER = {"X-Nexus-Live": "1"}


@contextmanager
def events(client, path):
    with closing(HTTPConnection("127.0.0.1", client.port, timeout=8)) as connection:
        cookies = "; ".join(f"{key}={value}" for key, value in client.cookies.items())
        connection.request("GET", path, headers={"Cookie": cookies})
        response = connection.getresponse()
        assert response.status == 200 and response.getheader("Content-Type") == "text/event-stream"
        assert response.getheader("Cache-Control") == "no-store"
        yield response


def event(response, name):
    lines = []
    while True:
        line = response.readline()
        assert line, f"Stream closed before {name}"
        if line == b"\n":
            if lines:
                break
        elif not line.startswith(b":"):
            lines.append(line)
    assert (lines[0], lines[-1]) == (f"event: {name}\n".encode(), b"data: 1\n"), lines
    assert lines[1:-1] == ([b"retry: 3000\n"] if name == "ready" else []), lines


def passive_feed(client, path, status=200):
    return client.request("GET", path, status, headers=LIVE_HEADER)[1]


def exercise(base, pg, worker):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_PAYMENTS="off",
               NEXUS_ANTIVIRUS_POLICY="local-structural")
    author, staff, other, guest = (Client(port) for _ in range(4))
    with site(port, env, base / "app.log") as process:
        for account, name in ((author, "author"), (staff, "agent"), (other, "other")):
            register(account, name, mail)
            login(account, name)
        pg.sql("INSERT INTO ops.support_agents SELECT account_id FROM people.usernames WHERE key='agent'")
        guest.get(INBOX, 303)
        guest.post(READ, dict(csrf="none", id=str(uuid.uuid4())), 303)
        assert "Уведомлений пока нет." in author.get(INBOX)
        ticket = author.post(CABINET, dict(csrf=csrf(author, CABINET), subject="Проверка уведомлений",
                                          body="Исходный закрытый текст поддержки."))
        number = ticket.rsplit("/", 1)[1]
        admin = QUEUE + "/" + number
        staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
        staff_proof = csrf(staff, admin)
        author.post(ticket + "/reply", dict(csrf=csrf(author, ticket), body="Уточнение автора."))
        assert pg.sql("SELECT count(*) FROM ops.notifications") == b"0"

        # Если событие не записалось, сообщение, файл и изменение статуса также откатываются.
        pg.sql("ALTER TABLE ops.notifications ADD CONSTRAINT fixture_refusal CHECK(false) NOT VALID")
        counts = "SELECT (SELECT count(*) FROM ops.ticket_entries),(SELECT count(*) FROM ops.ticket_attachments)"
        before = pg.sql(counts)
        attach(staff, admin, staff_proof, [("note.txt", b"fixture")], 503)
        staff.post(admin + "/close", dict(csrf=staff_proof), 503)
        assert pg.sql(counts) == before
        assert pg.sql("SELECT count(*) FROM ops.tickets WHERE closed_at IS NOT NULL") == b"0"
        pg.sql("ALTER TABLE ops.notifications DROP CONSTRAINT fixture_refusal")

        staff.post(admin + "/reply", dict(csrf=staff_proof, body="Закрытый текст ответа сотрудника."))
        after_reply = author.get(INBOX)
        assert "Поддержка ответила" in after_reply and "Непрочитанных: 1" in after_reply
        assert f'href="{ticket}"' in after_reply
        assert "Закрытый текст ответа сотрудника." not in after_reply
        assert "Уведомлений пока нет." in other.get(INBOX)
        assert "Уведомлений пока нет." in staff.get(INBOX)
        reply_id = pg.sql("SELECT id FROM ops.notifications WHERE kind='support_reply'").decode()
        read = dict(csrf=csrf(author, INBOX), id=reply_id)
        other.post(READ, dict(read, csrf=csrf(other, "/cabinet")), 404)
        author.post(READ, dict(read, csrf="bad"), 403)
        assert author.post(READ, read) == INBOX
        original_read = pg.sql("SELECT read_at FROM ops.notifications WHERE kind='support_reply'")
        assert original_read
        assert author.post(READ, read) == INBOX
        assert pg.sql("SELECT read_at FROM ops.notifications WHERE kind='support_reply'") == original_read

        def close(_):
            return Client(port, staff.cookies.copy()).post(admin + "/close", dict(csrf=staff_proof))

        with ThreadPoolExecutor(2) as threads:
            assert list(threads.map(close, range(2))) == [admin, admin]
        assert pg.sql("SELECT count(*) FROM ops.notifications WHERE kind='support_closed'") == b"1"
        page = author.get(INBOX)
        assert "Обращение закрыто" in page and "Прочитано" in page and "Непрочитанных: 1" in page
        assert page.index("Обращение закрыто") < page.index("Поддержка ответила")

        Client(port).get(ACCOUNT_EVENTS, 303)
        account_selector = "(SELECT account_id FROM people.usernames WHERE key='author')"
        pg.sql(f"UPDATE people.sessions SET idle_until=now()+interval '10 minutes' WHERE account_id={account_selector}")
        idle = pg.sql(f"SELECT idle_until FROM people.sessions WHERE account_id={account_selector}")
        with events(author, ACCOUNT_EVENTS) as author_events, events(other, ACCOUNT_EVENTS) as other_events:
            event(author_events, "ready")
            event(other_events, "ready")
            assert "Непрочитанных: 1" in passive_feed(author, INBOX)
            assert pg.sql(f"SELECT idle_until FROM people.sessions WHERE account_id={account_selector}") == idle
            closed_id = pg.sql("SELECT id FROM ops.notifications WHERE recipient IS NOT NULL AND kind='support_closed'").decode()
            assert author.post(READ, dict(read, id=closed_id)) == INBOX
            event(author_events, "changed")
            assert "Непрочитанных: 0" in passive_feed(author, INBOX)
            pg.sql(f"UPDATE people.sessions SET idle_until=now()-interval '1 second' WHERE account_id={account_selector}")
            event(author_events, "expired")
            passive_feed(author, INBOX, 303)
            # Другой аккаунт не получил changed при отметке чтения автора.
            pg.sql("UPDATE people.sessions SET revoked_at=now() WHERE account_id=(SELECT account_id FROM people.usernames WHERE key='other')")
            event(other_events, "expired")
        login(author, "author")
        login(other, "other")
        # Следующий блок проверяет сохранённый результат исходного сценария после перезапуска.
        pg.sql(f"UPDATE ops.notifications SET read_at=NULL WHERE id='{closed_id}'")

        guest_feed, recovered, guest_reply = verify_guest(pg, port, mail, guest, staff, other, reply_id)
        if not WINDOWS:
            with events(author, ACCOUNT_EVENTS) as updates, events(recovered, guest_feed + "/events") as guest_updates:
                event(updates, "ready")
                event(guest_updates, "ready")
                os.killpg(process.pid, signal.SIGTERM)
                assert updates.readline() == guest_updates.readline() == b""
                assert process.wait(timeout=8) == 0

    # Снимок прежней схемы отличается только отсутствием новой таблицы.
    assert pg.sql("SELECT count(*) FROM ops.notification_preferences") == b"0"
    pg.sql("DROP TABLE ops.notification_preferences")
    pg.stop()
    pg.start()
    with site(port, env, base / "restart.log"):
        page = author.get(INBOX)
        assert "Прочитано" in page and "Непрочитанных: 1" in page
        assert f'data-notice="{reply_id}"' in page
        assert "Уведомлений пока нет." in other.get(INBOX)
        assert pg.sql("SELECT read_at FROM ops.notifications WHERE kind='support_reply' AND recipient IS NOT NULL") == original_read
        guest_page = recovered.get(guest_feed)
        assert f'data-notice="{guest_reply}"' in guest_page and "Прочитано" in guest_page
        assert "Непрочитанных: 1" in guest_page
        guest.get(guest_feed, 404)

        # Записи с одинаковым временем проверяют вторую часть ключа курсора.
        pg.sql(f"""
            WITH entries AS (
                INSERT INTO ops.ticket_entries(id,ticket_id,author,staff,body)
                SELECT gen_random_uuid(),'{number}',account_id,true,'Проверка страницы'
                FROM people.usernames,generate_series(1,51) WHERE key='agent'
                RETURNING id,ticket_id
            )
            INSERT INTO ops.notifications(id,recipient,ticket_id,entry_id,kind,created_at)
            SELECT gen_random_uuid(),t.requester,t.id,e.id,'support_reply',now()-interval '1 hour'
            FROM entries e JOIN ops.tickets t ON t.id=e.ticket_id
        """)
        page = author.get(INBOX)
        first = set(re.findall(r'data-notice="([^"]+)"', page))
        link = re.search(r'rel="next" href="([^"]+)"', page)
        assert link and len(first) == 50
        more = set(re.findall(r'data-notice="([^"]+)"', author.get(INBOX + link[1])))
        assert len(more) == 3 and not first & more

        verify_preferences(pg, port, author, staff, other, recovered, guest_feed, reply_id)

    with site(port, env, base / "preferences-restart.log"):
        assert preference_state(author.get(PREFERENCES)) == (True, False)
        assert preference_state(other.get(PREFERENCES)) == (True, True)
        assert pg.sql(f"SELECT read_at FROM ops.notifications WHERE id='{reply_id}'") == original_read

    pg.sql("ALTER TABLE ops.notification_preferences RENAME COLUMN enabled TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.notification_preferences RENAME COLUMN obsolete TO enabled")

    pg.sql("ALTER TABLE ops.notifications RENAME COLUMN read_at TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.notifications RENAME COLUMN obsolete TO read_at")
    print("PASS account and guest notifications, private feeds, atomic rollback, session rotation, read state, restart and scoped live streams", flush=True)


def preference_state(page):
    return tuple(f'name="{key}" value="on" checked' in page for key in ("reply", "closed"))


def verify_preferences(pg, port, author, staff, other, guest, guest_feed, old_notice):
    unsigned = Client(port)
    unsigned.get(PREFERENCES, 303)
    unsigned.post(PREFERENCES, dict(csrf="none"), 303)
    guest.get(PREFERENCES, 303)
    assert PREFERENCES in author.get(INBOX) and PREFERENCES not in guest.get(guest_feed)
    defaults = author.get(PREFERENCES)
    assert preference_state(defaults) == (True, True)
    proof = dict(csrf=form_value(defaults, "csrf"))
    author.post(PREFERENCES, dict(csrf="invalid", closed="on"), 403)
    other.post(PREFERENCES, proof, 403)
    author.post(PREFERENCES, dict(proof, channel="webhook"), 422)
    author.post(PREFERENCES, dict(proof, reply="invalid"), 422)
    assert pg.sql("SELECT count(*) FROM ops.notification_preferences") == b"0"

    saved = author.post(PREFERENCES, proof)
    assert saved == PREFERENCES + "?saved=1"
    assert preference_state(author.get(saved)) == (False, False)
    assert "Настройки сохранены." in author.get(saved)
    first = pg.sql("SELECT updated_at FROM ops.notification_preferences ORDER BY category,channel")
    assert author.post(PREFERENCES, proof) == saved
    assert pg.sql("SELECT updated_at FROM ops.notification_preferences ORDER BY category,channel") == first
    assert preference_state(other.get(PREFERENCES)) == (True, True)

    def support_case(client, subject):
        ticket = client.post(CABINET, dict(csrf=csrf(client, CABINET), subject=subject, body="Вопрос."))
        number = ticket.rsplit("/", 1)[1]
        admin = QUEUE + "/" + number
        staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
        staff_proof = csrf(staff, admin)
        staff.post(admin + "/reply", dict(csrf=staff_proof, body="Ответ службы поддержки."))
        staff.post(admin + "/close", dict(csrf=staff_proof))
        kinds = pg.sql(f"SELECT kind FROM ops.notifications WHERE ticket_id='{number}' ORDER BY kind")
        assert "Ответ службы поддержки." in client.get(ticket)
        return kinds.splitlines()

    assert support_case(author, "Оба события отключены") == []
    assert support_case(other, "Другой аккаунт") == [b"support_closed", b"support_reply"]
    assert author.post(PREFERENCES, dict(proof, closed="on")) == saved
    assert preference_state(author.get(PREFERENCES)) == (False, True)
    assert support_case(author, "Только закрытие") == [b"support_closed"]
    assert author.post(PREFERENCES, dict(proof, reply="on")) == saved
    assert support_case(author, "Только ответ") == [b"support_reply"]
    assert f'data-notice="{old_notice}"' in author.get(INBOX)
    print("PASS channel defaults, private preferences, CSRF, repeat save and selective support notifications", flush=True)


def verify_guest(pg, port, mail, guest, staff, other, account_notice):
    def follow_latest(client, previous):
        (item,) = set(mail.glob("support-*.txt")) - previous
        link = urlsplit(item.read_text(encoding="utf-8").splitlines()[-1])
        verify = client.get(link.path + "?" + link.query)
        return client.post(link.path, dict(csrf=form_value(verify, "csrf"), token=form_value(verify, "token")))

    def create(client, email, subject):
        previous = set(mail.glob("support-*.txt"))
        assert client.post("/support/tickets", dict(csrf=csrf(client, "/support"), email=email,
                           subject=subject, body="Вопрос без кабинета.")) == "/support/pending"
        return follow_latest(client, previous)

    guest_ticket = create(guest, "guest@example.test", "Гостевой вопрос")
    number = guest_ticket.rsplit("/", 1)[1]
    guest_feed = guest_ticket + "/notifications"
    guest_read = guest_feed + "/read"
    assert guest_feed in guest.get(guest_ticket)
    assert "Уведомлений пока нет." in guest.get(guest_feed)
    other.get(guest_feed, 404)
    guest.get(INBOX, 303)
    guest.post(guest_ticket + "/reply", dict(csrf=csrf(guest, guest_ticket), body="Уточнение гостя."))
    assert pg.sql("SELECT count(*) FROM ops.notifications WHERE recipient IS NULL") == b"0"

    admin = QUEUE + "/" + number
    staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
    proof = csrf(staff, admin)
    stream = guest_feed + "/events"
    Client(port).get(stream, 404)
    with events(guest, stream) as updates:
        event(updates, "ready")
        staff.post(admin + "/reply", dict(csrf=proof, body="Закрытый текст ответа гостю."))
        event(updates, "changed")
        assert "Поддержка ответила" in passive_feed(guest, guest_feed)
    guest_reply = pg.sql(f"SELECT id FROM ops.notifications WHERE ticket_id='{number}' AND kind='support_reply'").decode()
    page = guest.get(guest_feed)
    assert "Поддержка ответила" in page and "Непрочитанных: 1" in page
    assert "Закрытый текст ответа гостю." not in page
    assert f'href="{guest_ticket}"' in page and f'data-notice="{guest_reply}"' in page
    assert "Уведомлений пока нет." in other.get(INBOX)
    assert "Уведомлений пока нет." in staff.get(INBOX)

    payload = dict(csrf=csrf(guest, guest_feed), id=guest_reply)
    other.post(guest_read, payload, 404)
    guest.post(guest_read, dict(payload, csrf="invalid"), 403)
    guest.post(guest_read, dict(payload, id=account_notice), 404)
    duplicate = Client(port)
    second_ticket = create(duplicate, "second@example.test", "Другое гостевое обращение")
    other_feed = second_ticket + "/notifications"
    duplicate.get(guest_feed, 404)
    duplicate.get(stream, 404)
    guest.get(other_feed, 404)
    duplicate.get(second_ticket + "/notifications")
    duplicate.post(guest_read, dict(csrf=csrf(duplicate, second_ticket), id=guest_reply), 404)
    assert guest.post(guest_read, payload) == guest_feed
    first_read = pg.sql(f"SELECT read_at FROM ops.notifications WHERE id='{guest_reply}'")
    assert first_read and guest.post(guest_read, payload) == guest_feed
    assert pg.sql(f"SELECT read_at FROM ops.notifications WHERE id='{guest_reply}'") == first_read

    staff.post(admin + "/close", dict(csrf=proof))
    staff.post(admin + "/close", dict(csrf=proof))
    assert pg.sql("SELECT count(*) FROM ops.notifications WHERE recipient IS NULL") == b"2"
    assert pg.sql("SELECT count(*) FROM ops.notifications WHERE recipient IS NOT NULL") == b"2"
    page = guest.get(guest_feed)
    assert "Обращение закрыто" in page and "Прочитано" in page and "Непрочитанных: 1" in page

    recovered = Client(port)
    previous = set(mail.glob("support-*.txt"))
    assert recovered.post("/support/access", dict(csrf=csrf(recovered, "/support/access"), number=number,
                          email="guest@example.test")) == "/support/pending"
    with events(guest, stream) as updates:
        event(updates, "ready")
        assert follow_latest(recovered, previous) == guest_ticket
        event(updates, "expired")
    guest.get(stream, 404)
    with events(recovered, stream) as updates:
        event(updates, "ready")
    guest.get(guest_feed, 404)
    guest.post(guest_read, payload, 404)
    assert "Прочитано" in recovered.get(guest_feed)
    assert first_read == pg.sql(f"SELECT read_at FROM ops.notifications WHERE id='{guest_reply}'")
    pg.sql(f"UPDATE ops.ticket_guest_access SET session_expires=now()-interval '1 second' WHERE ticket_id='{number}'")
    recovered.get(guest_feed, 404)
    pg.sql(f"UPDATE ops.ticket_guest_access SET session_expires=now()+interval '1 hour' WHERE ticket_id='{number}'")
    return guest_feed, recovered, guest_reply


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass PostgreSQL bin directory")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
    if not target.is_absolute():
        target = ROOT / "source" / target
    worker = target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    with TemporaryDirectory(prefix="nexus-notifications-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            exercise(base, pg, worker)
        finally:
            pg.stop()
