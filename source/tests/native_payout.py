"""Два заказа, независимые сессии, реестр Mock и восстановление."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
import os
import sys
import uuid

from native_accounts import (WINDOWS, PASSWORD, Client, NativePostgres, csrf, form_value,
                             free_port, login, register, site)
from native_checkout import publish
from finance_acceptance import restore, verify

PATH = "/cabinet/payouts"


def exercise(base, pg):
    port = free_port()
    mail = base / "mail"
    env = dict(os.environ, NEXUS_ENV="test", NEXUS_PAYMENTS="mock",
               NEXUS_MOCK_BPS="1000", NEXUS_MOCK_OUTCOME="success", NEXUS_MOCK_PAYOUT="declined",
               NEXUS_DATABASE_URL=pg.dsn, NEXUS_MAILBOX_DIR=str(mail),
               NEXUS_STORAGE_DIR=str(base / "objects"), NEXUS_ANTIVIRUS_POLICY="local-structural")
    seller, buyer, mod = (Client(port) for _ in range(3))

    def mode(value):
        pg.sql(f"UPDATE ops.finance_mode SET mode='{value}'")

    def change(name):
        seller.post("/cabinet/payout-destination", dict(csrf=token, recipient=name, password=PASSWORD))

    def quote(order, status=200):
        page = seller.request("POST", PATH, status, dict(csrf=token, order=order))[1]
        if status == 200:
            return dict(csrf=token, ticket=form_value(page, "ticket"), password=PASSWORD)

    def claim(order, amount):
        key = uuid.uuid4()
        buyer.post(f"/cabinet/orders/{order}/refund", dict(csrf=form["csrf"], amount=amount,
                                                         client_key=key, reason="Возврат"))
        return pg.sql(f"SELECT id FROM market.refunds WHERE client_key='{key}'").decode()

    def resolve(case, action="approve", status=303):
        mod.post(f"/admin/disputes/{case}/resolve", dict(csrf=csrf(mod, "/cabinet"),
                                                       action=action, reason="Подтверждено"), status)

    def balance(bucket):
        return int(pg.sql(f"SELECT amount_minor FROM money.balance_snapshots JOIN money.accounts ON id=account_id WHERE bucket='{bucket}'"))

    with site(port, env, base / "setup.log"):
        for client, name in ((seller, "alice"), (buyer, "bob"), (mod, "carol")):
            register(client, name, mail)
            login(client, name)
        for table in ("publication_moderators", "refund_reviewers"):
            pg.sql(f"INSERT INTO ops.{table}(account_id) SELECT account_id FROM people.usernames WHERE key='carol'")
        pg.sql("INSERT INTO ops.finance_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        _, free = publish(seller, mod, False)
        _, paid = publish(seller, mod, True)
        page = buyer.get("/market/mock")
        form = {k: form_value(page, k) for k in ("csrf", "version", "client_key", "bps", "accept")}
    env.update(NEXUS_MOCK_OUTCOME="offline")
    with site(port, env, base / "offline.log"):
        buyer.post("/checkout", form, 503)
        assert pg.sql("SELECT count(*) FROM mock.receipts") == b"0"
    env.update(NEXUS_MOCK_OUTCOME="success")
    with site(port, env, base / "online.log"):
        a = buyer.post("/checkout", form).split("/")[-1]
        b = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        assert buyer.post("/checkout", form).endswith(a)
        assert pg.sql("SELECT count(*) FROM market.settlements") == b"2"
        token = csrf(seller, PATH)
        change("mock-a")
        quote(b, 409)
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        old = quote(b)
        change("mock-b")
        seller.post(PATH, old, 409)
        quote(b, 409)
        pg.sql("UPDATE money.destinations SET usable_at=now()-interval '1 second'")
        stale = quote(a)
        case = claim(a, 30000)
        seller.post(PATH, stale, 409)
        quote(a, 409)
        resolve(case, "timeout")
        quote(a, 409)
        resolve(case, "reconcile")
        assert pg.sql(f"SELECT available FROM money.payable WHERE id='{a}'") == b"63000"
        resolve(claim(a, 70000))
        quote(a, 409)
        ticket = quote(b)
        seller.post(PATH, dict(ticket, password="invalid"), 401)
        # Только в одноразовой БД моделируем расхождение реестра.
        pg.sql("ALTER TABLE mock.refunds DISABLE TRIGGER keep_refunds; CREATE TABLE public.saved AS SELECT * FROM mock.refunds; DELETE FROM mock.refunds")
        seller.post(PATH, ticket, 409)
        pg.sql("INSERT INTO mock.refunds SELECT * FROM public.saved; DROP TABLE public.saved; ALTER TABLE mock.refunds ENABLE TRIGGER keep_refunds")
        seller.post(PATH, ticket)
        assert balance("hold") == 90000 and balance("reserved") == 0
        assert pg.sql("SELECT state FROM money.payouts WHERE state<>'quote'") == b"declined"
        mode("draining")
        buyer.post("/checkout", dict(form, client_key=uuid.uuid4()), 503)

    env.update(NEXUS_MOCK_PAYOUT="timeout")
    with site(port, env, base / "timeout.log"):
        requests = [quote(b), quote(b)]

        def send(payload):
            return Client(port, seller.cookies.copy()).post(PATH, payload, (303, 409))

        with ThreadPoolExecutor(2) as pool:
            assert list(pool.map(send, requests)).count(PATH) == 1
        for request in requests:
            seller.post(PATH, request, 409)
        quote(b, 409)
        assert balance("reserved") == 90000
        assert pg.sql("SELECT count(*) FROM mock.transfers WHERE outcome='paid'") == b"1"
        assert pg.sql("SELECT count(*) FROM money.reconciliation WHERE NOT matched") == b"1"
        mode("recovery")
    recovery = restore(base, pg, env)
    with site(port, env, base / "recover.log"):
        quote(b, 409)
        buyer.post("/checkout", dict(form, client_key=uuid.uuid4()), 503)
        assert balance("settlement") == 2680 and balance("acquiring") == 7320
        assert balance("commission") == 10000 and balance("reserved") == balance("hold") == 0
        assert pg.sql("SELECT count(*),bool_and(matched) FROM money.reconciliation") == b"6|t"
        verify(pg, mod, buyer, Client(port), free, paid, recovery)
        print("PASS A+B: gross 200000, refunds 100000, transfer 90000, acquiring 7320, net 2680. All 6 operations matched", flush=True)
        mode("normal")
        after = claim(b, 100000)
        resolve(after)
        assert pg.sql(f"SELECT state FROM market.refunds WHERE order_id='{b}'") == b"review"
        assert pg.sql("SELECT count(*) FROM mock.refunds") == b"2"
        pg.sql("DELETE FROM ops.finance_owners")
        resolve(after, "compensate", 404)
        pg.sql("INSERT INTO ops.finance_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        resolve(after, "compensate")
        resolve(after, "compensate")
        resolve(after, "dismiss", 409)
        assert pg.sql(f"SELECT revoked_at IS NOT NULL FROM market.entitlements WHERE order_id='{b}'") == b"t"
        assert balance("provider_due") == balance("compensation") == 100000
        assert balance("hold") == 0 and balance("settlement") == 2680
        third = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        blocked = quote(third)
        mode("recovery")
        seller.post(PATH, blocked, 409)
        mode("normal")
        partial = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        stale = quote(partial)
        disputed = claim(partial, 30000)
        seller.post(PATH, stale, 409)
        quote(partial, 409)

    env.update(NEXUS_MOCK_PAYOUT="paid")
    with site(port, env, base / "dispute.log"):
        quote(partial, 409)
        second_case = claim(partial, 10000)
        resolve(disputed, "reject")
        resolve(disputed, "reject")
        quote(partial, 409)
        resolve(second_case, "bank_open")
        resolve(second_case, "bank_denied")
        for order, expected in ((partial, 90000), (third, 63000)):
            if order == third:
                bank = claim(order, 30000)
                resolve(bank, "bank_open")
                quote(order, 409)
                resolve(bank, "bank_paid")
            ticket = quote(order)
            seller.post(PATH, ticket)
            seller.post(PATH, ticket, 409)
            quote(order, 409)
            assert pg.sql(f"SELECT amount FROM money.payouts WHERE order_id='{order}' AND state='paid'") == str(expected).encode()
        assert balance("hold") == balance("reserved") == 0
        payouts = mod.get("/admin/payouts")
        assert legacy in payouts and "Выплачено" in payouts and "mock-a" not in payouts and "mock-b" not in payouts
        buyer.get("/admin/payouts", 404)
        assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='payouts' AND allowed") == b"1"
        assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='payouts' AND NOT allowed") == b"1"
        mod.get("/admin/accounts", 404)
        pg.sql("INSERT INTO ops.admin_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        audit = mod.get("/admin/audit")
        assert "Просмотр выплат" in audit and "Компенсация недоплаты" in audit
        pg.sql("DELETE FROM ops.finance_owners WHERE account_id=(SELECT account_id FROM people.usernames WHERE key='carol')")
        mod.get("/admin/payouts", 404)
        assert "Компенсация недоплаты" not in mod.get("/admin/audit")
        pg.sql("INSERT INTO ops.finance_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        assert pg.sql("SELECT count(*) FROM money.payout_shortfalls") == b"0"
        assert pg.sql("SELECT count(*) FROM money.reconciliation WHERE NOT matched") == b"0"
        print("PASS partial dispute hold, restart, rejection, bank refund and payout replay", flush=True)
        denied = claim(partial, 20000)
        resolve(denied)
        resolve(denied, "dismiss")
        resolve(denied, "dismiss")
        bank = claim(partial, 10000)
        resolve(bank, "bank_open")
        resolve(bank, "bank_paid")
        resolve(bank, "dismiss", 409)
        resolve(bank, "compensate")
        assert balance("provider_due") == balance("compensation") == 110000
        assert pg.sql(f"SELECT revoked_at IS NULL FROM market.entitlements WHERE order_id='{partial}'") == b"t"

        # Временная БД воспроизводит правило до #43 только для одной выплаты.
        legacy = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        old_case = claim(legacy, 30000)
        pg.sql(f"""ALTER VIEW money.payable RENAME TO current_payable;
            CREATE VIEW money.payable AS SELECT id,seller,title,63000::bigint AS available
            FROM market.orders WHERE id='{legacy}'""")
        seller.post(PATH, quote(legacy))
        pg.sql("DROP VIEW money.payable; ALTER VIEW money.current_payable RENAME TO payable")
        resolve(old_case, "reject")
        assert balance("hold") == 27000
        panel = "/admin/finance"
        url = panel + "/correct"
        assert legacy in mod.get(panel)
        fix = dict(order=legacy, amount=27000, csrf=csrf(mod, panel), reason="Сверено")
        buyer.post(url, dict(fix, csrf=form["csrf"]), 404)
        mod.post(url, dict(fix, csrf="bad"), 403)
        mod.post(url, dict(fix, amount=27001), 409)
        mode("recovery")
        mod.post(url, fix, 409)
        mode("normal")
        # Моделируем расхождение обязательств при совпавших квитанциях.
        # Меняем только проекцию на одноразовой БД.
        pg.sql("ALTER VIEW money.seller_mismatches RENAME TO valid_sellers; CREATE VIEW money.seller_mismatches AS SELECT gen_random_uuid() AS seller")
        mod.post(url, fix, 409)
        pg.sql("DROP VIEW money.seller_mismatches; ALTER VIEW money.valid_sellers RENAME TO seller_mismatches")

        def correct(_):
            return Client(port, mod.cookies.copy()).post(url, fix, (303, 409))
        with ThreadPoolExecutor(2) as pool:
            assert list(pool.map(correct, range(2))).count(panel) == 1
        assert pg.sql("SELECT amount FROM money.corrections") == b"27000"
        assert pg.sql(f"SELECT sum(amount) FROM mock.transfers WHERE order_id='{legacy}'") == b"90000"
        assert balance("hold") == balance("available") == balance("reserved") == 0
    with site(port, env, base / "final.log"):
        mod.post(url, fix, 409)
        report = mod.get(panel)
        assert legacy not in report and "Расхождения остатков — 0" in report
        assert "Расхождения реестра — 0" in report and "Ожидают сверки — 0" in report
        payouts = mod.get("/admin/payouts")
        assert legacy in payouts and "Выплачено" in payouts and "mock-a" not in payouts and "mock-b" not in payouts
        buyer.get("/admin/payouts", 404)
        assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='payouts' AND allowed") == b"1"
        assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='payouts' AND NOT allowed") == b"1"
        mod.get("/admin/accounts", 404)
        pg.sql("INSERT INTO ops.admin_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        audit = mod.get("/admin/audit")
        assert "Просмотр выплат" in audit and "Компенсация недоплаты" in audit
        pg.sql("DELETE FROM ops.finance_owners WHERE account_id=(SELECT account_id FROM people.usernames WHERE key='carol')")
        mod.get("/admin/payouts", 404)
        assert "Компенсация недоплаты" not in mod.get("/admin/audit")
        pg.sql("INSERT INTO ops.finance_owners SELECT account_id FROM people.usernames WHERE key='carol'")
        assert pg.sql("SELECT count(*) FROM money.payout_shortfalls") == b"0"
        assert pg.sql("SELECT count(*) FROM money.reconciliation WHERE kind='correction' AND matched") == b"1"
        assert pg.sql("SELECT count(*) FROM money.journal WHERE effect_kind='mock_compensation'") == b"2"
        print("PASS post-transfer decisions, concurrent correction and final reconciliation", flush=True)
        unsupported = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        blocked = quote(unsupported)
    env.update(NEXUS_MOCK_PAYOUT="unsupported")
    with site(port, env, base / "unsupported.log"):
        seller.post(PATH, blocked)
        assert pg.sql(f"SELECT state FROM money.payouts WHERE order_id='{unsupported}'") == b"review"
        quote(unsupported, 409)
        review = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        resolve(claim(review, 30000), "unsupported")
        quote(review, 409)
        # Две заявки и спор за один заказ. Либо спор блокирует обе
        # котировки, либо единственный резерв требует отдельной сверки.
        fourth = buyer.post("/checkout", dict(form, client_key=uuid.uuid4())).split("/")[-1]
        pg.sql("UPDATE market.settlements SET paid_at=now()-interval '15 days'")
        tickets = [quote(fourth), quote(fourth)]
        with ThreadPoolExecutor(3) as pool:
            attempts = [pool.submit(send, ticket) for ticket in tickets]
            dispute = pool.submit(claim, fourth, 100000)
            won = sum(task.result() == PATH for task in attempts)
            resolve(dispute.result())
        assert won <= 1
        assert pg.sql(f"SELECT count(*) FROM mock.transfers WHERE order_id='{fourth}'") == str(won).encode()
        assert pg.sql(f"SELECT state FROM market.refunds WHERE order_id='{fourth}'") == (b"review" if won else b"paid")
        print("PASS destination delay, decline, unknown, restart, Draining/Recovery, post-payment refund and unsupported transfer", flush=True)


if __name__ == "__main__":
    with TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as folder:
        root = Path(folder)
        db = NativePostgres(root, Path(sys.argv[1]).resolve())
        try:
            db.start()
            exercise(root, db)
        finally:
            db.stop()
