"""Проверка Mock без сети провайдера и без реальных денежных операций."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from commit_relay import CommitRelay
from hashlib import sha256
import socketserver
import re
import threading
import time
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


CALLBACK = "/integrations/payments/mock/callback"


def exact(client, version, digest):
    for method in ("HEAD", "GET"):
        _, data = http_bytes(client, method, "/files/" + version, 200)
        if method == "GET":
            assert sha256(data).hexdigest() == digest
    page = client.get("/cabinet/library")
    assert version in page and digest in page


def once(pg, count):
    for table in ("market.settlements", "market.entitlements", "market.outbox"):
        assert int(pg.sql(f"SELECT count(*) FROM {table}")) == count
    for kind in ("mock_sale", "mock_fee"):
        assert int(pg.sql(f"SELECT count(*) FROM money.journal WHERE effect_kind='{kind}'")) == count


def lost_ack(pg, relay, guest, event):
    pg.sql("""
        CREATE FUNCTION test_pause() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$;
        CREATE CONSTRAINT TRIGGER test_pause AFTER INSERT ON market.outbox
          DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION test_pause();
    """)
    with ThreadPoolExecutor(1) as threads:
        request = threads.submit(guest.post, CALLBACK, dict(event_id=event), 503)
        for _ in range(75):
            if pg.sql("SELECT count(*) FROM pg_stat_activity WHERE wait_event='PgSleep'") == b"1":
                relay.armed.set()
                break
            time.sleep(.02)
        request.result()
    assert relay.dropped.is_set()
    pg.sql("DROP TRIGGER test_pause ON market.outbox")
    once(pg, 2)


def exercise(base, pg, relay):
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
        oid=order.rsplit("/",1)[1]
        assert f'data-order="{oid}"' in buyer.get("/cabinet/orders")
        assert oid not in author.get("/cabinet/orders") and oid not in mod.get("/cabinet/orders")
        guest.get("/cabinet/orders",303)
        guest.get("/cabinet/library",303)
        buyer.get("/cabinet/orders?after=bad",400)
        buyer.get("/cabinet/library?after=bad",400)
        for stranger in (author, mod):
            stranger.get(order, 404)
        guest.get(order, 303)
        buyer.post("/checkout", dict(form, version=free[1]), 409)
        buyer.post("/checkout", dict(form, bps=1200), 409)
        assert pg.sql("SELECT amount,currency,bps,fee,o.sha256=v.sha256 FROM market.orders o JOIN market.versions v ON v.id=o.version_id") == b"100000|RUB|1000|10000|t"
        version = paid[1]
        digest = pg.sql("SELECT encode(sha256,'hex') FROM market.orders").decode()
        exact(buyer, version, digest)
        for stranger in (author, mod, guest):
            downloads(stranger, paid, 404)
        assert "Покупки Mock</small><strong>1</strong>" in author.get("/author/resources")
        assert "Покупки Mock</small><strong>0</strong>" in buyer.get("/author/resources")
        assert pg.sql(f"SELECT total FROM market.download_totals WHERE version_id='{version}'")==b"1"
        event = pg.sql("SELECT id FROM mock.notifications").decode()
        guest.post(CALLBACK, dict(event_id=uuid.uuid4()), 404)
        guest.post(CALLBACK, dict(event_id=event), 204)
        for fields in ("'other',order_id,amount,currency,status", "merchant,gen_random_uuid(),amount,currency,status",
                       "merchant,order_id,1,currency,status", "merchant,order_id,amount,'USD',status",
                       "merchant,order_id,amount,currency,'waiting'"):
            invalid = pg.sql(f"INSERT INTO mock.notifications SELECT gen_random_uuid(),receipt,{fields} FROM mock.notifications WHERE id='{event}' RETURNING id")
            guest.post(CALLBACK, dict(event_id=invalid.decode()), 404)
        again = pg.sql(f"INSERT INTO mock.notifications SELECT gen_random_uuid(),receipt,merchant,order_id,amount,currency,status FROM mock.notifications WHERE id='{event}' RETURNING id").decode()
        with ThreadPoolExecutor(3) as threads:
            results = [threads.submit(Client(port).post, CALLBACK, dict(event_id=e), 204) for e in (again, event)]
            assert buyer.post("/checkout", form) == order
            for result in results:
                result.result()
        once(pg, 1)
        assert pg.sql("SELECT count(*) FROM market.payment_events") == b"2"
        assert pg.sql("SELECT amount_minor FROM money.balance_snapshots JOIN money.accounts ON id=account_id WHERE bucket='hold'") == b"90000"
    env.update(NEXUS_MOCK_BPS="1200", NEXUS_MOCK_OUTCOME="timeout")
    pg.stop()
    pg.start()
    proxied = dict(env, NEXUS_DATABASE_URL=pg.dsn.replace(
        f":{pg.port}/", f":{relay.server_address[1]}/") + "?sslmode=disable")
    with site(port, proxied, base / "timeout.log"):
        assert buyer.post("/checkout", form) == order
        assert "100 руб." in buyer.get(order)
        buyer.post("/checkout", dict(form, client_key=uuid.uuid4()), 409)
        retry = dict(form, client_key=str(uuid.uuid4()), bps="1200")
        buyer.post("/checkout", retry, 504)
        assert pg.sql("SELECT count(*) FROM mock.receipts") == b"2"
        second = pg.sql(f"SELECT id FROM mock.receipts WHERE id<>'{event}'").decode()
        pg.sql("ALTER TABLE market.outbox ADD CONSTRAINT test_reject CHECK(false) NOT VALID")
        guest.post(CALLBACK, dict(event_id=second), 503)
        once(pg, 1)
        pg.sql("ALTER TABLE market.outbox DROP CONSTRAINT test_reject")
        lost_ack(pg, relay, guest, second)
    pg.stop()
    pg.start()
    env.update(NEXUS_MOCK_OUTCOME="decline")
    with site(port, env, base / "decline.log"):
        recovered = buyer.post("/checkout", retry)
        assert "платёж подтверждён" in buyer.get(recovered)
        assert pg.sql("SELECT count(*) FROM market.payment_events") == b"3"
        declined = dict(retry, client_key=str(uuid.uuid4()))
        refused = buyer.post("/checkout", declined)
        assert "платёж отклонён" in buyer.get(refused)
        assert refused == buyer.post("/checkout", declined)
        assert pg.sql("SELECT count(*),sum(fee) FROM market.orders") == b"3|34000"
        assert pg.sql("SELECT count(*),count(*) FILTER(WHERE confirmed) FROM mock.receipts") == b"3|2"
        downloads(guest, free, 200)
        downloads(guest, paid, 404)
        guest.post(CALLBACK, dict(event_id=second), 204)
        once(pg, 2)
        draft = "/author" + paid[0]
        newer = upload(author, draft, zip_fixture(True, seed=8), paid=True)
        wait_state(author, draft, newer, "pending_review")
        mod.post(f"/admin/moderation/{newer}/decision", dict(csrf=csrf(mod, "/admin/moderation"),
                                                           decision="offer", reason="Новая версия"))
        downloads(buyer, (paid[0], newer), 404)
        exact(buyer, version, digest)
        page=buyer.get("/cabinet/library")
        assert page.count(f'href="/files/{version}"')==1
        assert f'/market/mock?version={newer}' in page
        assert form_value(buyer.get(f"/market/mock?version={newer}"),"version")==newer
        assert 'name="version"' not in buyer.get(f"/market/mock?version={version}")
        history=buyer.get("/cabinet/orders")
        assert "платёж отклонён" in history and "платёж подтверждён" in history
    pg.stop()
    pg.start()
    with site(port, env, base / "replacement.log"):
        exact(buyer, version, digest)
        downloads(buyer, (paid[0], newer), 404)
        from native_refund import refunds
        refunds(pg, buyer, author, mod, order, recovered)
        guest.post(CALLBACK, dict(event_id=event), 204)
        exact(buyer, version, digest)
        pg.sql(f"INSERT INTO market.antivirus_events(version_id,sha256,source,verdict,engine_database) SELECT id,sha256,'catalog','found','fixture/1' FROM market.versions WHERE id='{version}'")
        downloads(buyer, paid, 404)
        assert version not in buyer.get("/cabinet/library")
        assert "Выдача заблокирована" in buyer.get(recovered)
        pg.sql(f"INSERT INTO market.antivirus_events(version_id,sha256,source,verdict,engine_database) SELECT id,sha256,'catalog','clean','fixture/2' FROM market.versions WHERE id='{version}'")
        pg.sql("SELECT market.review_false_positive(event_id,'Test independent rights') FROM market.antivirus_events WHERE verdict='found'")
        exact(buyer, version, digest)
        pg.sql("UPDATE market.entitlements SET revoked_at=now() WHERE revoked_at IS NULL")
        guest.post(CALLBACK, dict(event_id=second), 204)
        downloads(buyer, paid, 404)
        once(pg, 2)
    # Состязание за новый заказ до первого начисления. Вторая покупка
    # остаётся без уведомления до сверки при следующем запуске.
    env.update(NEXUS_MOCK_OUTCOME="timeout")
    with site(port, env, base / "race.log"):
        fresh = dict(retry, version=newer, client_key=str(uuid.uuid4()))
        buyer.post("/checkout", fresh, 504)
        current = pg.sql(f"SELECT r.id FROM mock.receipts r JOIN market.orders o ON r.order_key=o.id WHERE o.client_key='{fresh['client_key']}'").decode()
        with ThreadPoolExecutor(2) as threads:
            delivery = threads.submit(guest.post, CALLBACK, dict(event_id=current), 204)
            buyer.post("/checkout", fresh)
            delivery.result()
        once(pg, 3)
        buyer.post("/checkout", dict(fresh, client_key=uuid.uuid4()), 504)
        # Нет callback, повторной покупки и перезапуска.
        deadline = time.monotonic() + 35
        while pg.sql("SELECT count(*) FROM market.settlements") != b"4":
            assert time.monotonic() < deadline, "automatic Mock recovery"
            time.sleep(.5)
        once(pg, 4)
        assert newer in buyer.get("/cabinet/library")
        assert 'href="/cabinet/library" aria-current="page"' in buyer.get("/cabinet/library")
        print("PASS automatic order recovery without restart", flush=True)
    with site(port, env, base / "reconcile.log"):
        once(pg, 4)
        assert version not in buyer.get("/cabinet/library")
        assert newer in buyer.get("/cabinet/library")
        assert 'href="/cabinet/library" aria-current="page"' in buyer.get("/cabinet/library")
        http_bytes(buyer, "GET", "/files/" + version, 404)
    print("PASS webhook replay, atomic failure, lost COMMIT, outbox, version hash, revocation and AV", flush=True)
    env.update(NEXUS_MOCK_OUTCOME="success")
    with site(port,env,base/"buyer-workspace.log"):
        # Второй покупатель получает только своё отдельное право.
        page=mod.get(f"/market/mock?version={newer}")
        second_form={k:form_value(page,k) for k in ("csrf","version","client_key","bps","accept")}
        other=mod.post("/checkout",second_form)
        other_id=other.rsplit("/",1)[1]
        assert other_id in mod.get("/cabinet/orders") and other_id not in buyer.get("/cabinet/orders")
        buyer.get(other,404)
        mod.get(order,404)
        assert newer in mod.get("/cabinet/library") and version not in mod.get("/cabinet/library")
        http_bytes(mod,"GET",f"/files/{newer}",200)
        http_bytes(mod,"GET",f"/files/{version}",404)
        free_update=upload(author,draft,zip_fixture(True,seed=89),label="3.0.0")
        wait_state(author,draft,free_update,"pending_review")
        mod.post(f"/admin/moderation/{free_update}/decision",dict(csrf=csrf(mod,"/admin/moderation"),decision="approve",reason="Бесплатное обновление"))
        update_page=buyer.get("/cabinet/library")
        assert "Актуальная бесплатная версия 3.0.0" in update_page and paid[0] in update_page
        http_bytes(buyer,"GET",f"/files/{newer}",200)
        http_bytes(guest,"GET",paid[0]+"/download",200)
        # 101 дополнительных непринятых оплатой снимков — пагинация без изменения журнала.
        pg.sql(f"""INSERT INTO market.orders(id,buyer,seller,client_key,version_id,sha256,title,license,amount,currency,bps,fee,accepted_at)
            SELECT gen_random_uuid(),buyer,seller,gen_random_uuid(),version_id,sha256,title,license,amount,currency,bps,fee,now()
            FROM market.orders CROSS JOIN generate_series(1,101) WHERE id='{oid}'""")
        expected=set(pg.sql(f"SELECT id FROM market.orders WHERE buyer=(SELECT buyer FROM market.orders WHERE id='{oid}')").decode().splitlines())
        seen=[]
        path="/cabinet/orders"
        while path:
            page=buyer.get(path)
            seen.extend(re.findall(r'data-order="([a-f0-9-]+)"',page))
            assert len(seen)<=len(expected)
            cursor=re.search(r'rel="next" href="([^"]+)"',page)
            path="/cabinet/orders"+cursor[1] if cursor else None
        assert set(seen)==expected and len(seen)==len(expected)
        assert other_id not in seen
    print("PASS buyer history pagination, owner isolation, exact purchased version and update offer",flush=True)
    env.update(NEXUS_PAYMENTS="off")
    with site(port, env, base / "off.log"):
        buyer.get("/market/mock", 404)
        buyer.get(order, 404)
        buyer.get("/cabinet/orders",404)
        buyer.get("/cabinet/library",404)
        http_bytes(guest,"GET",f"/files/{paid[1]}",404)
        downloads(guest,(paid[0],free_update),200)
        downloads(guest, free, 200)
    print("PASS Mock checkout, owner isolation, retries, tariff, timeout, decline, restart, GET/HEAD", flush=True)


if __name__ == "__main__":
    with TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as folder:
        root = Path(folder)
        db = NativePostgres(root, Path(sys.argv[1]).resolve())
        try:
            db.start()
            with socketserver.ThreadingTCPServer(("127.0.0.1", 0), CommitRelay) as relay:
                relay.pg_port = db.port
                relay.daemon_threads = True
                relay.armed = threading.Event()
                relay.dropped = threading.Event()
                threading.Thread(target=relay.serve_forever, daemon=True).start()
                try:
                    exercise(root, db, relay)
                finally:
                    relay.shutdown()
        finally:
            db.stop()
