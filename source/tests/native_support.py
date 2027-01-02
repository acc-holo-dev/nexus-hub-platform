"""Проверка P27 через HTTP и отдельную PostgreSQL."""
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from native_accounts import (ROOT, WINDOWS, PASSWORD, Client, NativePostgres,
                             csrf, free_port, login, register, run, site)

CABINET = "/cabinet/tickets"
QUEUE = "/admin/support"


def exercise(base, pg, worker):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_PAYMENTS="off",
               NEXUS_ANTIVIRUS_POLICY="local-structural")
    owner, author, first, second, guest = (Client(port) for _ in range(5))
    subject = "Личная заявка о скачивании"
    original = "Первое закрытое сообщение <b>проверка</b>"
    with site(port, env, base / "app.log"):
        for client, name in ((owner, "owner"), (author, "author"), (first, "first"), (second, "second")):
            register(client, name, mail)
            login(client, name)
        run([worker, "admin-owner", "grant", "owner"], env=env)

        def set_support(name, enable):
            identifier = pg.sql(f"SELECT account_id FROM people.usernames WHERE key='{name}'").decode()
            path = "/admin/accounts/" + identifier
            owner.post(path, dict(csrf=csrf(owner, path), role="support", enabled=str(enable).lower(),
                                  expected=str(not enable).lower(), reason="Проверка P27", password=PASSWORD))

        set_support("first", True)
        set_support("second", True)
        assert "Назначение сотрудника поддержки" in owner.get("/admin/audit")
        for path in (CABINET, QUEUE):
            guest.get(path, 303)
        owner.get(QUEUE, 404)  # Роль владельца сама по себе не даёт доступ к поддержке.
        token = csrf(author, CABINET)
        author.post(CABINET, dict(csrf=token, subject="  ", body=original), 422)
        author.post(CABINET, dict(csrf="invalid", subject=subject, body=original), 403)
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"0"
        path = author.post(CABINET, dict(csrf=token, subject=subject, body=original))
        staff_path = QUEUE + "/" + path.rsplit("/", 1)[1]
        assert subject in author.get(CABINET)
        assert "проверка" in author.get(path) and "<b>проверка</b>" not in author.get(path)
        assert subject not in owner.get(CABINET)
        owner.get(path, 404)
        owner.post(path + "/reply", dict(csrf=csrf(owner, "/cabinet"), body="Чужой ответ"), 404)
        for staff in (first, second):
            staff.get(path, 404)
            staff.get(staff_path, 404)
            queue = staff.get(QUEUE)
            assert "Взять в работу" in queue and subject not in queue and "проверка" not in queue

        claims = [csrf(client, QUEUE) for client in (first, second)]

        def claim(pair):
            client, proof = pair
            return client.post(staff_path + "/claim", dict(csrf=proof), (303, 404))

        first.post(staff_path + "/claim", dict(csrf="invalid"), 403)
        with ThreadPoolExecutor(2) as threads:
            results = list(threads.map(claim, zip((first, second), claims)))
        assert results.count(staff_path) == 1
        winner, other, name = (first, second, "first") if results[0] else (second, first, "second")
        assert "проверка" in winner.get(staff_path)
        other.get(staff_path, 404)
        other.post(staff_path + "/reply", dict(csrf=csrf(other, "/cabinet"), body="Чужой ответ"), 404)
        assert subject not in other.get(QUEUE)
        assert "В работе" in author.get(path)
        # 3900 кириллических символов превышают стандартный 16-КиБ лимит URL-формы.
        winner.post(staff_path + "/reply", dict(csrf=csrf(winner, staff_path), body="Ж" * 3900))
        assert "Ж" * 3900 in author.get(path)
        set_support(name, False)
        winner.get(QUEUE, 404)
        winner.get(staff_path, 404)
        assert subject not in other.get(QUEUE)
        other.post(staff_path + "/claim", dict(csrf=csrf(other, QUEUE)))
        staff_token = csrf(other, staff_path)
        author.post(path + "/reply", dict(csrf=token, body="Уточнение автора"))
        other.post(staff_path + "/reply", dict(csrf=staff_token, body="Скачивание восстановлено."))
        author.post(staff_path + "/close", dict(csrf=token), 404)
        other.post(staff_path + "/close", dict(csrf=staff_token))
        other.post(staff_path + "/close", dict(csrf=staff_token))
        assert "Обращение закрыто" in author.get(path)
        author.post(path + "/reply", dict(csrf=token, body="После закрытия"), 409)
        other.post(staff_path + "/reply", dict(csrf=staff_token, body="После закрытия"), 409)
        assert pg.sql("SELECT count(*) FROM ops.ticket_entries") == b"4"
        # Сотрудник не может взять собственную заявку.
        own = other.post(CABINET, dict(csrf=csrf(other, CABINET), subject="Заявка сотрудника", body="Своё обращение"))
        own_staff = QUEUE + "/" + own.rsplit("/", 1)[1]
        other.post(own_staff + "/claim", dict(csrf=staff_token), 404)

    pg.stop()
    pg.start()
    with site(port, env, base / "restart.log"):
        page = author.get(path)
        assert "Уточнение автора" in page and "Скачивание восстановлено" in page and "Обращение закрыто" in page
        assert "Скачивание восстановлено" in other.get(staff_path)
        winner.get(staff_path, 404)
        owner.get(path, 404)
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode == 0
    pg.sql("ALTER TABLE ops.ticket_entries RENAME COLUMN body TO obsolete")
    result = subprocess.run([worker, "schema"], env=env, capture_output=True, timeout=30)
    assert result.returncode != 0 and pg.password.encode() not in result.stderr
    pg.sql("ALTER TABLE ops.ticket_entries RENAME COLUMN obsolete TO body")
    assert pg.sql("SELECT count(*) FROM ops.tickets") == b"2"
    print("PASS support roles, private thread, concurrent claim, reassignment, closure and restart", flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass PostgreSQL bin directory")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
    if not target.is_absolute():
        target = ROOT / "source" / target
    worker = target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    with TemporaryDirectory(prefix="nexus-support-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            exercise(base, pg, worker)
        finally:
            pg.stop()
