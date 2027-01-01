"""Возвраты проверяются на покупках из native_checkout."""
from concurrent.futures import ThreadPoolExecutor
from uuid import uuid4

from native_accounts import Client, csrf, form_value


def refunds(pg, buyer, author, reviewer, order, other):
    pg.sql("INSERT INTO ops.refund_reviewers SELECT account_id FROM people.usernames WHERE key='carol'")
    token = csrf(reviewer, "/cabinet")
    page = buyer.get(order)
    form = dict(csrf=form_value(page, "csrf"), amount=30000, reason="Ошибка версии",
                client_key=form_value(page, "client_key"))
    url = order + "/refund"
    author.post(url, dict(form, csrf=csrf(author, "/cabinet")), 404)
    with ThreadPoolExecutor(2) as pool:
        assert list(pool.map(lambda _: Client(buyer.port, buyer.cookies.copy()).post(url, form), range(2))) == [order, order]
    buyer.post(url, dict(form, amount=1), 409)
    buyer.post(url, dict(form, client_key=uuid4(), amount=70001), 409)

    def case(key):
        return "/admin/disputes/" + pg.sql(f"SELECT id FROM market.refunds WHERE client_key='{key}'").decode() + "/resolve"

    def resolve(path, action, expected=303):
        reviewer.post(path, dict(csrf=token, action=action, reason="Проверка Mock"), expected)

    first = case(form["client_key"])
    assert first in reviewer.get("/admin/disputes")
    buyer.get("/admin/disputes", 404)
    buyer.post(first, dict(csrf=form["csrf"], action="approve", reason="self"), 404)
    resolve(first, "timeout")
    resolve(first, "approve", 409)
    resolve(first, "reconcile")
    resolve(first, "reconcile")
    assert pg.sql("SELECT amount,fee,state FROM market.refunds") == b"30000|3000|paid"
    assert pg.sql("SELECT count(*) FROM market.entitlements WHERE revoked_at IS NOT NULL") == b"0"
    oid = order.split("/")[-1]
    assert pg.sql(f"SELECT amount-r.paid,fee-(SELECT sum(fee) FROM market.refunds) FROM market.orders o JOIN market.refund_totals r ON r.order_id=o.id WHERE o.id='{oid}'") == b"70000|7000"
    keys = [uuid4(), uuid4()]

    def request(key):
        return Client(buyer.port, buyer.cookies.copy()).post(url, dict(form, client_key=key, amount=70000), (303, 409))

    with ThreadPoolExecutor(2) as pool:
        results = list(pool.map(request, keys))
    assert results.count(order) == 1
    second = case(keys[results.index(order)])
    resolve(second, "approve")
    resolve(second, "approve")
    buyer.post(url, dict(form, client_key=uuid4(), amount=1), 409)
    assert pg.sql("SELECT sum(amount),sum(fee),count(journal_id) FROM market.refunds") == b"100000|10000|2"
    assert pg.sql("SELECT count(*) FROM mock.refunds") == b"2"
    assert pg.sql("SELECT order_id FROM market.entitlements WHERE revoked_at IS NOT NULL").decode() == oid
    detail=buyer.get(order)
    assert "Право отозвано" in detail and "возвращено" in detail
    assert 'name="client_key"' not in detail
    assert "Право отозвано" in buyer.get("/cabinet/orders")
    key = uuid4()
    buyer.post(other + "/refund", dict(form, client_key=key, amount=1000))
    bank = case(key)
    resolve(bank, "bank_open")
    resolve(bank, "approve", 409)
    resolve(bank, "bank_paid")
    resolve(bank, "bank_paid")
    key = uuid4()
    buyer.post(other + "/refund", dict(form, client_key=key, amount=99000))
    resolve(case(key), "unsupported")
    buyer.post(other + "/refund", dict(form, client_key=uuid4(), amount=1), 409)
    assert pg.sql("SELECT count(*) FROM market.refunds WHERE state='review'") == b"1"
    assert pg.sql("SELECT count(*) FROM mock.refunds WHERE channel='bank'") == b"1"
    assert pg.sql("SELECT amount_minor FROM money.balance_snapshots JOIN money.accounts ON id=account_id WHERE bucket='acquiring'") == b"7320"
    print("PASS Mock refunds 300+700, replay, concurrency, bank dispute and review", flush=True)
