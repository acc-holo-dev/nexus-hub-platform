"""Приёмка SMTP-подтверждений и границы публичного HTTPS origin."""
import os
import re
import subprocess
import sys
import uuid
from email import policy
from email.parser import BytesParser
from http.client import HTTPConnection
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from native_accounts import (ROOT, WINDOWS, PASSWORD, Client, NativePostgres, csrf,
                             form_value, free_port, login, site)
from native_notification_email import smtp_fixture

REGISTER = "/register"
ACCOUNT_VERIFY = "/account/verify"
SUPPORT = "/support"
TICKETS = SUPPORT + "/tickets"
GUEST_VERIFY = SUPPORT + "/verify"
ACCESS = SUPPORT + "/access"
PENDING = SUPPORT + "/pending"


def smtp_link(smtp, recipient, path, authority, code=250):
    envelope, raw, result = smtp.received.get(timeout=8)
    assert envelope == f"<{recipient}>".encode() and result == code
    body = BytesParser(policy=policy.default).parsebytes(raw).get_content()
    assert "Закрытая тема" not in body and "Закрытый текст" not in body
    links = re.findall(r"https?://[^\s]+", body)
    assert len(links) == 1
    url = urlsplit(links[0])
    assert (url.scheme, url.netloc, url.path) == ("http", authority, path)
    assert url.query.startswith("token=")
    return url.path + "?" + url.query


def confirmation_form(client, link):
    markup = client.get(link)
    return dict(csrf=form_value(markup, "csrf"), token=form_value(markup, "token"))


def exercise(base, pg, smtp):
    port = free_port()
    authority = f"127.0.0.1:{port}"
    env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_STORAGE_DIR=str(base / "objects"),
               NEXUS_ENV="test", NEXUS_PAYMENTS="off", NEXUS_ANTIVIRUS_POLICY="local-structural",
               NEXUS_NOTIFICATION_SMTP="test", NEXUS_SMTP_HOST="127.0.0.1",
               NEXUS_SMTP_PORT=str(smtp.server_address[1]), NEXUS_SMTP_FROM="notifications@example.test")
    env.pop("NEXUS_MAILBOX_DIR", None)
    worker = ROOT / "source" / Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug"
    worker = worker / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
    account, guest, recovered = (Client(port) for _ in range(3))
    with site(port, env, base / "smtp.log"):
        email = "account@example.test"
        payload = dict(username="account", email=email, password=PASSWORD, csrf=csrf(account, REGISTER))
        smtp.results.put(451)
        account.post(REGISTER, payload, 503)
        uncommitted = smtp_link(smtp, email, ACCOUNT_VERIFY, authority, 451)
        assert pg.sql("SELECT count(*) FROM people.accounts") == b"0"
        account.post(ACCOUNT_VERIFY, confirmation_form(account, uncommitted), 422)

        assert account.post(REGISTER, payload, headers={"X-Forwarded-Host": "other.example.test"}) == ACCOUNT_VERIFY
        original = smtp_link(smtp, email, ACCOUNT_VERIFY, authority)
        assert "локального почтового ящика" not in account.get(ACCOUNT_VERIFY)
        pg.sql("UPDATE people.challenges SET expires_at=now()-interval '1 second'")
        account.post(ACCOUNT_VERIFY, confirmation_form(account, original), 422)
        assert account.post("/login", dict(login="account", password=PASSWORD, csrf=csrf(account, "/login"))) == ACCOUNT_VERIFY
        fresh = smtp_link(smtp, email, ACCOUNT_VERIFY, authority)
        verify = confirmation_form(account, fresh)
        assert pg.sql("SELECT status FROM people.accounts") == b"pending"
        assert account.post(ACCOUNT_VERIFY, verify) == "/login"
        account.post(ACCOUNT_VERIFY, verify, 422)
        login(account, "account")

        address = "guest@example.test"
        payload = dict(csrf=csrf(guest, SUPPORT), email=address, subject="Закрытая тема", body="Закрытый текст.")
        smtp.results.put(550)
        guest.post(TICKETS, payload, 503)
        uncommitted = smtp_link(smtp, address, GUEST_VERIFY, authority, 550)
        assert pg.sql("SELECT count(*) FROM ops.ticket_guest_access") == b"0"
        guest.post(GUEST_VERIFY, confirmation_form(guest, uncommitted), 422)
        assert guest.post(TICKETS, payload) == PENDING
        fresh = smtp_link(smtp, address, GUEST_VERIFY, authority)
        verify = confirmation_form(guest, fresh)
        assert pg.sql("SELECT count(*) FROM ops.tickets") == b"0"
        ticket = guest.post(GUEST_VERIFY, verify)
        guest.post(GUEST_VERIFY, verify, 422)
        assert "Закрытый текст." in guest.get(ticket)

        recovery = dict(csrf=csrf(recovered, ACCESS), number=ticket.rsplit("/", 1)[1], email=address)
        assert recovered.post(ACCESS, dict(recovery, number=str(uuid.uuid4()))) == PENDING
        assert smtp.received.empty()
        smtp.results.put(451)
        assert recovered.post(ACCESS, recovery) == PENDING
        uncommitted = smtp_link(smtp, address, GUEST_VERIFY, authority, 451)
        recovered.post(GUEST_VERIFY, confirmation_form(recovered, uncommitted), 422)
        assert "Закрытый текст." in guest.get(ticket)
        assert recovered.post(ACCESS, recovery) == PENDING
        fresh = smtp_link(smtp, address, GUEST_VERIFY, authority)
        assert recovered.post(GUEST_VERIFY, confirmation_form(recovered, fresh)) == ticket
        guest.get(ticket, 404)
        assert "Закрытый текст." in recovered.get(ticket)

    public_host = "hub.example.test"
    public = dict(env, NEXUS_PUBLIC_ORIGIN=f"https://{public_host}", NEXUS_NOTIFICATION_SMTP="starttls")
    for mode in ("off", "test"):
        result = subprocess.run([worker, "serve"], env=dict(public, NEXUS_NOTIFICATION_SMTP=mode),
                                capture_output=True, timeout=15)
        assert result.returncode != 0 and b"STARTTLS".lower() in result.stderr.lower()
    with site(port, public, base / "public.log"):
        client = Client(port)
        client.request("GET", REGISTER, 400, headers={"X-Forwarded-Host": public_host})
        connection = HTTPConnection("127.0.0.1", port, timeout=10)
        try:
            connection.request("GET", REGISTER, headers={"Host": public_host})
            response = connection.getresponse()
            assert response.status == 200 and "; Secure" in response.getheader("Set-Cookie", "")
            response.read()
        finally:
            connection.close()
        _, markup = client.request("GET", REGISTER, 200, headers={"Host": public_host})
        payload = dict(username="tls_required", email="tls@example.test", password=PASSWORD, csrf=form_value(markup, "csrf"))
        client.post(REGISTER, payload, 403, headers={"Host": public_host, "Origin": "https://other.example.test"})
        client.post(REGISTER, payload, 503, headers={"Host": public_host, "Origin": f"https://{public_host}"})
        assert smtp.received.empty(), "STARTTLS required before sending any SMTP DATA"
        assert pg.sql("SELECT count(*) FROM people.accounts WHERE email_norm='tls@example.test'") == b"0"
    assert not list(base.rglob("*.txt"))
    print("PASS SMTP registration and renewal, guest verification and recovery, rejection rollback, HTTPS origin and Secure cookie",
          flush=True)


if __name__ == "__main__":
    with TemporaryDirectory(prefix="nexus-confirmation-smtp-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        pg = NativePostgres(base, Path(sys.argv[1]).resolve())
        try:
            pg.start()
            with smtp_fixture() as smtp:
                exercise(base, pg, smtp)
        finally:
            pg.stop()
