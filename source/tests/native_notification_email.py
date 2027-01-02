"""Приёмка конфигурации и доставки уведомлений по SMTP."""
from contextlib import contextmanager
from email import policy
from email.parser import BytesParser
import os
from pathlib import Path
from queue import Empty, Queue
import socketserver
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import time

from native_accounts import (ROOT, WINDOWS, Client, NativePostgres, csrf,
                             free_port, login, register, site)
from native_notifications import CABINET, INBOX, PREFERENCES, QUEUE


class SmtpHandler(socketserver.StreamRequestHandler):
    def handle(self):
        def send(line):
            self.wfile.write(line + b"\r\n")

        send(b"220 loopback SMTP fixture")
        recipient = b""
        while command := self.rfile.readline():
            verb = command.split(b" ", 1)[0].strip().upper()
            if verb in (b"EHLO", b"HELO", b"MAIL", b"RSET"):
                send(b"250 OK")
            elif verb == b"RCPT":
                recipient = command.partition(b":")[2].strip()
                send(b"250 OK")
            elif verb == b"DATA":
                send(b"354 end with dot")
                body = []
                while line := self.rfile.readline():
                    if line == b".\r\n":
                        break
                    body.append(line[1:] if line.startswith(b"..") else line)
                try:
                    code = self.server.results.get_nowait()
                except Empty:
                    code = 250
                self.server.received.put((recipient, b"".join(body), code))
                send(f"{code} fixture".encode())
                if code != 250:
                    return
            elif verb == b"QUIT":
                send(b"221 bye")
                return
            else:
                send(b"502 unavailable")


@contextmanager
def smtp_fixture():
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), SmtpHandler) as server:
        server.daemon_threads = True
        server.received, server.results = Queue(), Queue()
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(timeout=5)


def wait_state(pg, event, state, attempt, seconds=15):
    deadline = time.monotonic() + seconds
    expected = f"{state}|{attempt}".encode()
    while time.monotonic() < deadline:
        actual = pg.sql(f"SELECT state,attempt FROM ops.notification_email_deliveries WHERE event_id='{event}'")
        if actual == expected:
            return
        time.sleep(0.2)
    raise AssertionError((expected, actual))


def support_case(author, staff, subject):
    ticket = author.post(CABINET, dict(csrf=csrf(author, CABINET), subject=subject, body="Закрытая переписка."))
    number = ticket.rsplit("/", 1)[1]
    admin = QUEUE + "/" + number
    staff.post(admin + "/claim", dict(csrf=csrf(staff, QUEUE)))
    proof = csrf(staff, admin)
    staff.post(admin + "/reply", dict(csrf=proof, body="Закрытый ответ."))
    staff.post(admin + "/close", dict(csrf=proof))
    return number


def exercise(base, pg, smtp):
    port = free_port()
    mail = base / "mail"
    worker = ROOT / "source" / "target" / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    if target := os.environ.get("CARGO_TARGET_DIR"):
        worker = ROOT / "source" / target / "debug" / worker.name
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_PAYMENTS="off",
               NEXUS_ANTIVIRUS_POLICY="local-structural", NEXUS_ENV="test",
               NEXUS_NOTIFICATION_SMTP="test", NEXUS_SMTP_HOST="127.0.0.1",
               NEXUS_SMTP_PORT=str(smtp.server_address[1]), NEXUS_SMTP_FROM="notifications@example.test")
    off = dict(env, NEXUS_NOTIFICATION_SMTP="off")
    author, staff, other = (Client(port) for _ in range(3))
    with site(port, off, base / "pre-smtp.log"):
        for client, name in ((author, "author"), (staff, "agent"), (other, "other")):
            address = register(client, name, mail)
            if client is author:
                confirmed = address
            login(client, name)
        pg.sql("INSERT INTO ops.support_agents SELECT account_id FROM people.usernames WHERE key='agent'")
        assert author.post(PREFERENCES, dict(csrf=csrf(author, PREFERENCES), email_closed="on"), 422) is None
        support_case(author, staff, "До подписки")
        assert pg.sql("SELECT count(*) FROM ops.notification_email_deliveries") == b"0"

    # Прежняя схема содержала ленту и ограничение только для in_app.
    pg.sql("""
        DROP TABLE ops.notification_email_deliveries;
        ALTER TABLE ops.notification_preferences
          DROP CONSTRAINT notification_preferences_channels_allowed,
          ADD CHECK (channel='in_app');
    """)
    with site(port, env, base / "smtp.log"):
        defaults = author.get(PREFERENCES)
        assert 'name="email_closed" value="on" checked' not in defaults
        choice = dict(csrf=csrf(author, PREFERENCES), email_closed="on")
        other.post(PREFERENCES, choice, 403)
        author.post(PREFERENCES, dict(choice, recipient="other@example.test"), 422)
        author.post(PREFERENCES, choice)
        smtp.results.put(451)
        event = support_case(author, staff, "Скрытая тема для проверки SMTP")
        wait_state(pg, event, "queued", 1)
        first = smtp.received.get(timeout=5)
        assert first[2] == 451
        assert pg.sql(f"SELECT count(*) FROM ops.notifications WHERE ticket_id='{event}'") == b"0"
        assert pg.sql("SELECT count(*) FROM ops.notification_email_deliveries") == b"1"

    with site(port, env, base / "smtp-restart.log"):
        pg.sql(f"UPDATE ops.notification_email_deliveries SET next_attempt_at=now() WHERE event_id='{event}'")
        wait_state(pg, event, "sent", 2)
        second = smtp.received.get(timeout=5)
        messages = [BytesParser(policy=policy.default).parsebytes(data) for _, data, _ in (first, second)]
        assert first[0] == second[0] == f"<{confirmed}>".encode()
        assert second[2] == 250 and messages[0]["Message-ID"] == messages[1]["Message-ID"]
        assert str(messages[1]["Subject"]) == "Обращение в NEXUS HUB закрыто"
        body = messages[1].get_content()
        assert "Поддержка" in body and "Скрытая тема" not in body and "Закрытый ответ" not in body and "token=" not in body

        smtp.results.put(550)
        rejected = support_case(author, staff, "Постоянный отказ")
        wait_state(pg, rejected, "failed", 1)
        assert smtp.received.get(timeout=5)[2] == 550
        support_case(other, staff, "Другой аккаунт")
        assert pg.sql("SELECT count(*) FROM ops.notification_email_deliveries") == b"2"

    with site(port, off, base / "smtp-paused.log"):
        stale_consent = support_case(author, staff, "Отмена старого согласия")
        author.post(PREFERENCES, dict(csrf=csrf(author, PREFERENCES)))

    with site(port, env, base / "smtp-resumed.log"):
        author.post(PREFERENCES, choice)
        wait_state(pg, stale_consent, "cancelled", 1)
        assert smtp.received.empty()

        author.post(PREFERENCES, dict(csrf=choice["csrf"], email_reply="on"))
        reply_ticket = support_case(author, staff, "Подписка только на ответы")
        reply = pg.sql(f"SELECT id FROM ops.ticket_entries WHERE ticket_id='{reply_ticket}' AND staff").decode()
        wait_state(pg, reply, "sent", 1)
        reply_envelope, reply_message, reply_code = smtp.received.get(timeout=5)
        assert reply_envelope == f"<{confirmed}>".encode() and reply_code == 250
        assert str(BytesParser(policy=policy.default).parsebytes(reply_message)["Subject"]) == "Поддержка NEXUS HUB ответила"
        assert not pg.sql(f"SELECT id FROM ops.notification_email_deliveries WHERE event_id='{reply_ticket}'")
        author.post(PREFERENCES, choice)

    # Требуемый STARTTLS не отправит почту серверу без TLS.
    starttls = dict(env, NEXUS_NOTIFICATION_SMTP="starttls")
    with site(port, starttls, base / "smtp-starttls.log"):
        refused_tls = support_case(author, staff, "SMTP без STARTTLS")
        wait_state(pg, refused_tls, "queued", 1)
        assert smtp.received.empty()

    with site(port, off, base / "smtp-address.log"):
        pg.sql(f"UPDATE ops.notification_email_deliveries SET next_attempt_at=now()+interval '1 hour' WHERE event_id='{refused_tls}'")
        stale_address = support_case(author, staff, "Изменение подтверждённого адреса")
        pg.sql("UPDATE people.accounts SET email_delivery='new@example.test', email_verified_at=clock_timestamp() WHERE email_norm='author@example.test'")
        pg.sql(f"UPDATE ops.notification_email_deliveries SET state='sending',lease_until=now()-interval '1 second',attempt=1 WHERE event_id='{stale_address}'")
    with site(port, env, base / "smtp-address-restart.log"):
        wait_state(pg, stale_address, "cancelled", 2)
        assert smtp.received.empty()

    pg.sql("ALTER TABLE ops.notification_email_deliveries RENAME COLUMN consent_at TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.notification_email_deliveries RENAME COLUMN obsolete TO consent_at")
    print("PASS SMTP delivery, opt-in, private content, retry, stable Message-ID, TLS refusal, expired lease, cancellation and upgrade", flush=True)


if __name__ == "__main__":
    with TemporaryDirectory(prefix="nexus-notification-smtp-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            with smtp_fixture() as smtp:
                exercise(base, pg, smtp)
        finally:
            pg.stop()
