"""Проверка Mock без сети провайдера и без реальных денежных операций."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
import os
import subprocess
import sys
import uuid

from native_accounts import (WINDOWS, Client, NativePostgres, csrf, form_value,
                             free_port, login, register, site)
from native_publication import http_bytes, server_binary, upload, wait_state, zip_fixture


def publish(author, moderator, paid):
    draft = author.post("/author/resources", dict(
        csrf=csrf(author, "/author/resources"), title="Mock MTA" if paid else "Free MTA",
        description="Тестовая версия для проверки заказа."))
    version = upload(author, draft, zip_fixture(True, seed=7 if paid else 6), paid=paid)
    wait_state(author, draft, version, "pending_review")
    path = f"/admin/moderation/{version}/decision"
    form = dict(csrf=csrf(moderator, "/admin/moderation"), reason="Проверено", decision="approve")
    if paid:
        moderator.post(path, form, 409)
        form["decision"] = "offer"
    moderator.post(path, form)
    wait_state(author, draft, version, "offered" if paid else "published")
    return draft.removeprefix("/author"), version


def downloads(client, resource, expected):
    card, version = resource
    for url in (card + "/download", "/files/" + version):
        for method in ("GET", "HEAD"):
            _, data = http_bytes(client, method, url, expected)
            if expected == 200 and method == "GET":
                assert data.startswith(b"PK")


def exercise(base, pg):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_ENV="test", NEXUS_PAYMENTS="mock",
               NEXUS_MOCK_BPS="1000", NEXUS_MOCK_OUTCOME="success",
               NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_ANTIVIRUS_POLICY="local-structural")
    for override in (dict(NEXUS_ENV="production"), dict(NEXUS_PAYMENTS="unknown")):
        result = subprocess.run([server_binary(), "serve"], env={**env, **override},
                                capture_output=True, timeout=15)
        assert result.returncode and b"Mock" in result.stderr
    author, buyer, mod, guest = (Client(port) for _ in range(4))
    with site(port, env, base / "first.log"):
        for client, name in ((author, "alice"), (buyer, "bob"), (mod, "carol")):
            register(client, name, mail)
            login(client, name)
        pg.sql("INSERT INTO ops.publication_moderators(account_id) SELECT account_id FROM people.usernames WHERE key='carol'")
        free = publish(author, mod, False)
        paid = publish(author, mod, True)
        downloads(guest, free, 200)
        downloads(guest, paid, 404)
        downloads(buyer, paid, 404)
        page = buyer.get("/market/mock")
        form = {k: form_value(page, k) for k in ("csrf", "version", "client_key", "bps", "accept")}
        assert form["version"] == paid[1]
        author.post("/checkout", dict(form, csrf=csrf(author, "/cabinet")), 409)
        buyer.post("/checkout", dict(form, accept="no"), 422)
        buyer.post("/checkout", dict(form, csrf="bad"), 403)
        buyer.post("/checkout", dict(form, amount="1"), 422)
        with ThreadPoolExecutor(2) as threads:
            orders = list(threads.map(lambda _: Client(port, buyer.cookies.copy()).post("/checkout", form), range(2)))
        order = orders[0]
        assert order.startswith("/cabinet/orders/") and order == orders[1]
        assert "платёж подтверждён" in buyer.get(order)
        for stranger in (author, mod):
            stranger.get(order, 404)
        guest.get(order, 303)
        buyer.post("/checkout", dict(form, version=free[1]), 409)
        buyer.post("/checkout", dict(form, bps=1200), 409)
        assert pg.sql("SELECT amount,currency,bps,fee,o.sha256=v.sha256 FROM market.orders o JOIN market.versions v ON v.id=o.version_id") == b"100000|RUB|1000|10000|t"
        downloads(buyer, paid, 404)
    env.update(NEXUS_MOCK_BPS="1200", NEXUS_MOCK_OUTCOME="timeout")
    pg.stop()
    pg.start()
    with site(port, env, base / "timeout.log"):
        assert buyer.post("/checkout", form) == order
        assert "100 руб." in buyer.get(order)
        buyer.post("/checkout", dict(form, client_key=uuid.uuid4()), 409)
        retry = dict(form, client_key=str(uuid.uuid4()), bps="1200")
        buyer.post("/checkout", retry, 504)
        assert pg.sql("SELECT count(*) FROM mock.receipts") == b"2"
    pg.stop()
    pg.start()
    env.update(NEXUS_MOCK_OUTCOME="decline")
    with site(port, env, base / "decline.log"):
        recovered = buyer.post("/checkout", retry)
        assert "платёж подтверждён" in buyer.get(recovered)
        declined = dict(retry, client_key=str(uuid.uuid4()))
        refused = buyer.post("/checkout", declined)
        assert "платёж отклонён" in buyer.get(refused)
        assert refused == buyer.post("/checkout", declined)
        assert pg.sql("SELECT count(*),sum(fee) FROM market.orders") == b"3|34000"
        assert pg.sql("SELECT count(*),count(*) FILTER(WHERE confirmed) FROM mock.receipts") == b"3|2"
        downloads(guest, free, 200)
        downloads(guest, paid, 404)
    env.update(NEXUS_PAYMENTS="off")
    with site(port, env, base / "off.log"):
        buyer.get("/market/mock", 404)
        buyer.get(order, 404)
        downloads(guest, paid, 404)
        downloads(guest, free, 200)
    print("PASS Mock checkout, owner isolation, retries, tariff, timeout, decline, restart, GET/HEAD", flush=True)


if __name__ == "__main__":
    with TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as folder:
        root = Path(folder)
        db = NativePostgres(root, Path(sys.argv[1]).resolve())
        try:
            db.start()
            exercise(root, db)
        finally:
            db.stop()
