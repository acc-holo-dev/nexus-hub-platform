"""Run the account scenario against a disposable native PostgreSQL cluster."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.client import HTTPConnection
from http.cookies import SimpleCookie
from pathlib import Path
from tempfile import TemporaryDirectory, TemporaryFile
from urllib.parse import urlencode, urlsplit
import os
import re
import secrets
import signal
import socket
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
WINDOWS = os.name == "nt"
PASSWORD = "local scenario password 4"


def sandbox_checks(worker, base):
    # Контрольный файл читается владельцем, локальный порт действительно открыт.
    private = base / "sandbox-private.txt"
    private.write_bytes(b"private")
    assert private.read_bytes() == b"private"
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        port = listener.getsockname()[1]
        with socket.create_connection(("127.0.0.1", port), timeout=2):
            listener.accept()[0].close()
        keys = ("SystemRoot", "USERPROFILE", "LOCALAPPDATA", "APPDATA") if WINDOWS else ()
        broker_env = {key: os.environ[key] for key in keys if key in os.environ}
        started = time.monotonic()
        result = subprocess.run(
            [worker, "__scan-probe"], cwd=base, env=broker_env, capture_output=True,
            input=f"{private}\n{port}\n".encode(), timeout=29,
        )
        elapsed = time.monotonic() - started
        assert result.stdout == b"protected", (result.returncode, result.stdout, result.stderr)
        assert result.returncode != 0 and elapsed >= 9, (result.returncode, elapsed)
        listener.setblocking(False)
        try:
            connection, _ = listener.accept()
        except BlockingIOError:
            pass
        else:
            connection.close()
            raise AssertionError("Sandbox connected to the private listener")
        if WINDOWS:
            # Отдельно проверяем время CPU дочернего процесса. Завершение
            # по таймеру посредника или родителя не засчитывается.
            measurement = re.fullmatch(rb"cpu_ms=(\d+)", result.stderr.strip())
            assert measurement and 9900 <= int(measurement[1]) < 11000, result.stderr
            print(f"PASS Windows sandbox total CPU {int(measurement[1])} ms", flush=True)
            assert not list(base.glob("Nexus.Scan.*")), "Worker copy was left behind"
        else:
            assert result.returncode == -signal.SIGKILL, result.returncode
    print("PASS sandbox denies private read, loopback and excess memory, OS stops CPU loop", flush=True)

    if WINDOWS:
        # Нельзя войти в парсер напрямую без токена AppContainer.
        result = subprocess.run(
            [worker, "__scan-contained"], input=b"invalid", capture_output=True, timeout=5,
        )
    else:
        import resource

        def restrict_address_space():
            ceiling = 192 * 1024 * 1024
            resource.setrlimit(resource.RLIMIT_AS, (ceiling, ceiling))

        result = subprocess.run(
            [worker, "__scan-worker"], preexec_fn=restrict_address_space,
            input=b"invalid", capture_output=True, timeout=5,
        )
    assert result.returncode == 1 and not result.stdout, result.returncode
    print("PASS missing sandbox or unavailable limits prevent a ZIP verdict", flush=True)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def native_path(bin_dir, name):
    return str(bin_dir / (name + (".exe" if WINDOWS else "")))


def run(command, **kwargs):
    # Дочерний сервер Windows может унаследовать PIPE от pg_ctl. Временные
    # файлы позволяют дождаться только утилиты, не дожидаясь закрытия PIPE сервером.
    with TemporaryFile() as stdout, TemporaryFile() as stderr:
        timeout = kwargs.pop("timeout", 60)
        result = subprocess.run(command, stdout=stdout, stderr=stderr, timeout=timeout, **kwargs)
        if result.returncode:
            # Never include environment variables, SQL input, cookies, or mailbox URLs.
            stderr.seek(0)
            detail = stderr.read().decode("utf-8", "replace").strip()
            if Path(command[0]).stem == "cargo":
                stdout.seek(0)
                detail += "\n" + stdout.read().decode("utf-8", "replace").strip()
            raise RuntimeError(detail)
        stdout.seek(0)
        return stdout.read()


class NativePostgres:
    def __init__(self, base, binaries):
        self.binary = binaries
        self.data = base / "postgres"
        self.log = base / "postgres.log"
        self.port = free_port()
        self.password = secrets.token_hex(24)
        self.admin_password = secrets.token_hex(24)
        self.provisioned = False
        if WINDOWS:
            # initdb and pg_ctl use a restricted token. Python 3.13 gives its temp
            # directory an ACL that excludes this token. Grant access only here.
            run(["icacls", str(base), "/grant", "*S-1-5-32-545:(OI)(CI)M"])
        admin_password_file = base / "postgres-password"
        admin_password_file.write_text(self.admin_password + "\n", encoding="ascii")
        try:
            run([
                native_path(binaries, "initdb"), "-D", str(self.data), "-U", "postgres",
                "--encoding=UTF8", "--no-locale", "--auth=scram-sha-256",
                "--pwfile", str(admin_password_file),
            ])
        finally:
            admin_password_file.unlink()
        if not WINDOWS:
            # Под Unix отдельный сервер для начальной настройки роли не нужен.
            output = run(
                [native_path(binaries, "postgres"), "--single", "-D", str(self.data), "postgres"],
                input=self.setup_sql(),
            )
            if b"ERROR:" in output:
                raise RuntimeError("Could not provision the test role and database.")
            self.provisioned = True

    def setup_sql(self):
        return (
            f"CREATE ROLE nexus_test LOGIN PASSWORD '{self.password}';\n"
            "CREATE DATABASE nexus OWNER nexus_test;\n"
        ).encode("ascii")
    @property
    def dsn(self):
        return f"postgresql://nexus_test:{self.password}@127.0.0.1:{self.port}/nexus"

    def sql(self, statement):
        return run([
            native_path(self.binary, "psql"), "-XAtqw", "-v", "ON_ERROR_STOP=1",
            "-h", "127.0.0.1", "-p", str(self.port), "-U", "nexus_test", "-d", "nexus",
        ], input=statement.encode(), env=dict(os.environ, PGPASSWORD=self.password)).strip()

    def start(self):
        run([
            native_path(self.binary, "pg_ctl"), "-D", str(self.data), "-l", str(self.log),
            "-o", f"-p {self.port} -c listen_addresses=127.0.0.1 -c unix_socket_directories=",
            "-w", "-t", "30", "start",
        ])
        if not self.provisioned:
            # На Windows pg_ctl запускает сервер с ограниченными правами.
            run([
                native_path(self.binary, "psql"), "-X", "-w", "-v", "ON_ERROR_STOP=1",
                "-h", "127.0.0.1", "-p", str(self.port), "-U", "postgres", "-d", "postgres",
            ], input=self.setup_sql(), env=dict(os.environ, PGPASSWORD=self.admin_password))
            self.provisioned = True

    def stop(self):
        if (self.data / "postmaster.pid").exists():
            run([
                native_path(self.binary, "pg_ctl"), "-D", str(self.data),
                "-w", "-t", "20", "-m", "fast", "stop",
            ])


class Client:
    def __init__(self, port, cookies=None):
        self.port = port
        self.cookies = dict(cookies or {})

    def request(self, method, path, status, form=None, headers=None):
        request_headers = dict(headers or {})
        if self.cookies:
            request_headers["Cookie"] = "; ".join(f"{key}={value}" for key, value in self.cookies.items())
        data = urlencode(form) if form is not None else None
        if data is not None:
            request_headers["Content-Type"] = "application/x-www-form-urlencoded"
        connection = HTTPConnection("127.0.0.1", self.port, timeout=12)
        try:
            connection.request(method, path, data, request_headers)
            response = connection.getresponse()
            body = response.read().decode("utf-8")
            for key, value in response.getheaders():
                if key.lower() == "set-cookie":
                    cookie = SimpleCookie(value)
                    for name, morsel in cookie.items():
                        if morsel["max-age"] == "0":
                            self.cookies.pop(name, None)
                        else:
                            self.cookies[name] = morsel.value
            # Query strings may contain a private verification token.
            assert response.status in (status if isinstance(status, tuple) else (status,)), (method, urlsplit(path).path, response.status, status)
            assert response.getheader("Referrer-Policy") == "strict-origin"
            return response.getheader("Location"), body
        finally:
            connection.close()

    def get(self, path, status=200):
        return self.request("GET", path, status)[1]

    def post(self, path, form, status=303, headers=None):
        return self.request("POST", path, status, form, headers)[0]


def form_value(markup, name):
    match = re.search(r'name="' + re.escape(name) + r'" value="([^"]+)"', markup)
    assert match, f"Missing form field {name}"
    return match[1]


def csrf(client, path):
    return form_value(client.get(path), "csrf")


def register(client, username, mailbox):
    email = f"{username}@example.test"
    payload = dict(username=username, email=email, password=PASSWORD, csrf=csrf(client, "/register"))
    assert client.post("/register", payload, headers={"Origin": f"http://127.0.0.1:{client.port}"}) == "/account/verify"
    messages = list(mailbox.glob(f"{username}-*.txt"))
    assert len(messages) == 1
    url = messages[0].read_text(encoding="utf-8").splitlines()[-1]
    verification = urlsplit(url)
    assert verification.netloc == f"127.0.0.1:{client.port}"
    assert verification.path == "/account/verify"
    form = client.get(verification.path + "?" + verification.query)
    client.get(f"/profile/{username}", 404)
    payload = dict(csrf=form_value(form, "csrf"), token=form_value(form, "token"))
    assert client.post("/account/verify", payload) == "/login"
    client.post("/account/verify", payload, 422)
    return email


def login(client, login_name):
    payload = dict(login=login_name, password=PASSWORD, csrf=csrf(client, "/login"))
    assert client.post("/login", payload) == "/cabinet"
    assert "nexus_session" in client.cookies


def stop_process(process):
    if process.poll() is not None:
        return
    if WINDOWS:
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, timeout=15)
    else:
        os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        if WINDOWS:
            process.kill()
        else:
            os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=10)


@contextmanager
def site(port, environment, logfile):
    authority = urlsplit(environment.get("NEXUS_PUBLIC_ORIGIN", "")).netloc
    headers = {"Host": authority} if authority else {}
    command = ["cmd.exe", "/d", "/c", "startup.cmd", "serve"] if WINDOWS else ["./startup.sh", "serve"]
    with logfile.open("wb") as stream:
        process = subprocess.Popen(
            command, cwd=ROOT, env=dict(environment, NEXUS_LISTEN=f"127.0.0.1:{port}"),
            stdout=stream, stderr=subprocess.STDOUT, start_new_session=not WINDOWS,
        )
        try:
            for _ in range(250):
                if process.poll() is not None:
                    raise RuntimeError(logfile.read_text(encoding="utf-8", errors="replace"))
                try:
                    Client(port).request("GET", "/health/ready", 200, headers=headers)
                    break
                except OSError:
                    time.sleep(0.2)
            else:
                raise RuntimeError("NEXUS HUB readiness timeout")
            yield process
        finally:
            stop_process(process)


def first_run(port, mailbox):
    guest, alice, bob, spare = (Client(port) for _ in range(4))
    assert guest.request("GET", "/cabinet", 303)[0] == "/login"
    assert "NEXUS HUB" in guest.get("/")
    guest.request("GET", "/", 400, headers={"Host": "invalid.test"})
    alice_email = register(alice, "alice", mailbox)
    bob_email = register(bob, "bob", mailbox)
    rejected_password = dict(login=alice_email, password="wrong-password", csrf=csrf(guest, "/login"))
    guest.post("/login", rejected_password, 401)
    login(alice, alice_email)
    login(bob, "bob")
    login(spare, "alice")

    assert 'href="/login"' in guest.get("/") and 'href="/cabinet"' not in guest.get("/")
    for path in ("/", "/cabinet", "/market", "/profile/bob", "/author/resources"):
        page = alice.get(path)
        assert "@alice" in page and 'href="/register"' not in page
        assert 'href="/cabinet/library"' not in page
        assert 'href="/cabinet/orders"' not in page
        assert 'href="/admin/moderation"' not in page and 'href="/login"' not in page
    page = alice.get("/cabinet")
    revision = form_value(page, "version")
    def write(client, label):
        form = dict(display_name=label, bio="<b>" + label + "</b>",
                    csrf=csrf(client, "/cabinet"), version=revision)
        return client.request("POST", "/cabinet/profile", (303, 409), form)
    with ThreadPoolExecutor(max_workers=2) as threads:
        futures = [threads.submit(write, alice, "Left"), threads.submit(write, spare, "Right")]
        results = [f.result() for f in futures]
    assert [r[0] for r in results].count("/cabinet") == 1
    conflict = next(body for location, body in results if not location)
    assert "Профиль уже изменён" in conflict and "Left" in conflict and "Right" in conflict
    assert "<b>" not in conflict and int(form_value(conflict, "version")) == int(revision) + 1
    page = alice.get("/cabinet")
    assert form_value(page, "version") == form_value(conflict, "version")
    print("PASS concurrent profile writes, one conflict with escaped draft and current version", flush=True)
    payload = dict(display_name="Алиса", version=form_value(page, "version"), bio="<strong>private bio</strong>", csrf=csrf(alice, "/cabinet"))
    alice.post("/cabinet/profile", payload)
    assert "private bio" in alice.get("/cabinet")
    public = bob.get("/profile/alice")
    assert "Алиса" in public and "private bio" not in public and alice_email not in public
    assert alice_email not in bob.get("/cabinet") and bob_email not in guest.get("/profile/bob")

    bob_csrf = csrf(bob, "/cabinet")
    bob.post("/cabinet/profile", dict(payload, csrf=bob_csrf, account_id="alice", display_name="Изменил Боб"), 422)
    bob.post("/profile/alice", dict(payload, csrf=bob_csrf), 405)
    alice.post("/cabinet/profile", dict(payload, csrf="invalid"), 403)
    alice.post("/cabinet/profile", payload, 403, headers={"Origin": "http://example.test"})
    assert "Алиса" in guest.get("/profile/alice")

    visible = dict(payload, version=form_value(alice.get("/cabinet"), "version"), show_bio="yes", bio="<strong>public bio</strong>")
    alice.post("/cabinet/profile", visible)
    public = guest.get("/profile/alice")
    assert "&lt;strong&gt;" in public or "&#60;strong&#62;" in public
    assert "<strong>public bio</strong>" not in public
    assert "public bio" in bob.get("/profile/alice") and alice_email not in public

    action = re.search(r'action="/cabinet/sessions/([^"]+)/revoke"', alice.get("/cabinet"))
    assert action, "Expected a second active session for Alice"
    target = "/cabinet/sessions/" + action[1] + "/revoke"
    bob.post(target, {"csrf": bob_csrf}, 404)
    assert "Личный кабинет" in spare.get("/cabinet")
    spare_cookie = dict(spare.cookies)
    alice.post(target, {"csrf": csrf(alice, "/cabinet")})
    assert Client(port, spare_cookie).request("GET", "/cabinet", 303)[0] == "/login"
    assert 'href="/login"' in Client(port, spare_cookie).get("/")
    print("PASS two accounts, explicit confirmation, denied cross-account changes, CSRF, public projection and server-side revoke", flush=True)
    return dict(alice.cookies), dict(bob.cookies), spare_cookie


def verify_pages(postgres, port, cookies):
    sql = postgres.sql
    alice, bob = (Client(port, dict(c)) for c in cookies[:2])
    guest = Client(port)
    sql("""
        INSERT INTO ops.publication_moderators(account_id)
          SELECT account_id FROM people.usernames WHERE key='bob';
        INSERT INTO market.products(id, owner_id, title, description, created_at)
          SELECT gen_random_uuid(), account_id, 'page-' || n, '', now() FROM people.usernames,
            generate_series(1,101) n WHERE key='alice';
        INSERT INTO market.versions(id, product_id, delivery, state, size_bytes, sha256, published_at)
          SELECT gen_random_uuid(), id, 'free', 'published', 1, decode(repeat('00',32),'hex'), now()
          FROM market.products WHERE title LIKE 'page-%';
        INSERT INTO market.versions(id, product_id, delivery, state, size_bytes, sha256, created_at)
          SELECT gen_random_uuid(), id, 'free', 'pending_review', 1, decode(repeat('00',32),'hex'), now()-interval '1 day'
          FROM market.products WHERE title LIKE 'page-%';
        INSERT INTO market.versions(id, product_id, delivery, state, size_bytes, sha256)
          SELECT gen_random_uuid(), id, 'free', 'rejected', 1, decode(repeat('00',32),'hex')
          FROM market.products, generate_series(1,99) WHERE title='page-1';
        INSERT INTO people.sessions(id,account_id,auth_epoch,subject_hash,idle_until,absolute_until)
          SELECT gen_random_uuid(),a.id,a.auth_epoch,sha256(n::text::bytea),now()+interval '10 minutes',
                 now()+interval '1 day' FROM people.accounts a JOIN people.usernames u ON a.id=u.account_id,
                 generate_series(1,101) n WHERE u.key='alice';
    """)
    draft = "/author/resources/" + sql("SELECT id FROM market.products WHERE title='page-1'").decode()
    expected = {str(n) for n in range(1,102)}
    checks = [
        (guest, "/market", r"page-([0-9]+)"),
        (alice, "/author/resources", r"page-([0-9]+)"),
        (bob, "/admin/moderation", r"page-([0-9]+)"),
        (alice, draft, r'id="version-([^"]+)"'),
        (alice, "/cabinet", r'action="/cabinet/sessions/([^"]+)/revoke"'),
    ]
    pages = [client.get(path) for client, path, _ in checks]
    assert 'href="/admin/moderation"' in bob.get("/cabinet")
    sql("""
        WITH product AS (
          INSERT INTO market.products(id,owner_id,title,description)
          SELECT gen_random_uuid(),account_id,'newer','' FROM people.usernames WHERE key='alice' RETURNING id
        )
        INSERT INTO market.versions(id,product_id,delivery,state,size_bytes,sha256,published_at)
          SELECT gen_random_uuid(),id,'free','published',1,decode(repeat('00',32),'hex'),now() FROM product;
    """)
    for (client, path, pattern), page in zip(checks, pages):
        seen = []
        for number in range(3):
            values = re.findall(pattern, page)
            assert len(values) == (50, 50, 1)[number], (path, number, len(values))
            seen.extend(values)
            next_link = re.search(r'rel="next" href="([^"]+)"', page)
            assert bool(next_link) == (number < 2)
            if next_link:
                page = client.get(path + next_link[1])
        assert len(set(seen)) == 101
        if pattern.startswith("page-"):
            assert set(seen) == expected
        client.get(path + "?after=invalid", 400)
    bob.get(draft, 404)
    assert "page-" not in bob.get("/author/resources")
    sql("DELETE FROM ops.publication_moderators WHERE account_id IN (SELECT account_id FROM people.usernames WHERE key='bob')")
    assert 'href="/admin/moderation"' not in bob.get("/cabinet")
    bob.get("/admin/moderation", 403)
    print("PASS 5 lists of 101 tied rows, concurrent insert, role grant and revoke, malformed cursor", flush=True)


def verify_administration(pg, port, cookies, worker, env):
    sql = pg.sql
    owner, member = (Client(port, dict(c)) for c in cookies[:2])
    guest = Client(port)
    target = sql("SELECT account_id FROM people.usernames WHERE key='bob'").decode()
    path = "/admin/accounts/" + target
    for url in ("/admin", "/admin/accounts", path, "/admin/audit"):
        guest.get(url, 303)
        member.get(url, 404)
    run([worker, "admin-owner", "grant", "alice"], env=env)
    assert "Административная панель" in owner.get("/admin")
    assert "bob@example.test" in owner.get(path)
    assert "bob@example.test" not in owner.get("/admin/accounts")
    assert 'href="/admin/finance"' not in owner.get("/admin")
    assert 'href="/admin/moderation"' not in owner.get("/admin")
    command = dict(csrf=csrf(owner, path), role="moderator", enabled="true", expected="false",
                   reason="Назначение для проверки", password=PASSWORD)
    member.post(path, dict(command, csrf=csrf(member, "/cabinet")), 404)
    owner.post(path, dict(command, csrf="bad"), 403)
    owner.post(path, dict(command, password="wrong"), 401)
    for role in ("owner", "finance"):
        owner.post(path, dict(command, role=role), 422)
    def grant(_):
        return Client(port, owner.cookies.copy()).post(path, command, (303, 409))

    with ThreadPoolExecutor(2) as threads:
        assert list(threads.map(grant, range(2))).count(path) == 1
    owner.post(path, command, 409)
    assert 'href="/admin/moderation"' in member.get("/admin")
    member.get("/admin/accounts", 404)
    member.get("/admin/audit", 404)
    member.get("/admin/moderation")
    owner.post(path, dict(command, enabled="false", expected="true", reason="Отзыв для проверки"))
    member.get("/admin/moderation", 403)
    member.get("/admin", 404)
    owner.post(path, dict(command, role="reviewer", reason="Назначение по спорам"))
    member.get("/admin", 404)
    assert 'href="/admin/disputes"' not in member.get("/cabinet")
    audit = owner.get("/admin/audit")
    for reason in ("Назначение для проверки", "Отзыв для проверки", "Назначение по спорам", "Локальный оператор"):
        assert reason in audit
    assert sql("SELECT count(*) FROM ops.role_events") == b"4"
    sql("""
      WITH a AS (
        INSERT INTO people.accounts(id,public_id,email_norm,email_delivery,password_phc)
        SELECT gen_random_uuid(),gen_random_uuid(),'adminpage'||n||'@example.test',
            'adminpage'||n||'@example.test','fixture' FROM generate_series(1,101)n RETURNING id,email_norm
      ), u AS (
        INSERT INTO people.usernames(key,account_id) SELECT split_part(email_norm,'@',1),id FROM a
      )
      INSERT INTO people.profiles(account_id,display_name) SELECT id,split_part(email_norm,'@',1) FROM a
    """)
    links = set()
    url = "/admin/accounts?q=adminpage"
    for count in (50, 50, 1):
        page = owner.get(url)
        found = set(re.findall(r'data-account="([^"]+)"', page))
        assert len(found) == count and not found & links
        links |= found
        more = re.search(r'rel="next" href="([^"]+)"', page)
        if more:
            url = "/admin/accounts" + more[1].replace("&amp;", "&")
        else:
            assert count == 1
    assert len(links) == 101
    owner.get("/admin/accounts?after=bad", 400)
    run([worker, "admin-owner", "revoke", "alice"], env=env)
    owner.get("/admin/accounts", 404)
    run([worker, "admin-owner", "grant", "alice"], env=env)
    print("PASS administration roles, audit, stale form, CSRF, password, pagination and immediate revoke", flush=True)


def after_restart(port, cookie_sets):
    alice, bob, revoked = (Client(port, cookies) for cookies in cookie_sets)
    assert "Алиса" in alice.get("/cabinet")
    assert "Назначение по спорам" in alice.get("/admin/audit")
    assert "bob@example.test" in bob.get("/cabinet")
    assert "public bio" in Client(port).get("/profile/alice")
    assert revoked.request("GET", "/cabinet", 303)[0] == "/login"
    snapshot = dict(alice.cookies)
    assert alice.post("/logout", {"csrf": csrf(alice, "/cabinet")}) == "/"
    assert "nexus_session" not in alice.cookies
    assert Client(port, snapshot).request("GET", "/cabinet", 303)[0] == "/login"
    print("PASS PostgreSQL and application restart, profile/session persistence and logout revocation", flush=True)


def verify_schema(postgres, worker, environment):
    sql = postgres.sql
    with ThreadPoolExecutor(max_workers=4) as threads:
        starts = [threads.submit(run, [worker, "schema"], env=environment) for _ in range(4)]
        for start in starts:
            start.result()
    assert not sql("SELECT to_regclass('public._sqlx_migrations')")
    sql("UPDATE ops.storage_limits SET max_owner_files = 37")
    run([worker, "schema"], env=environment)
    assert sql("SELECT max_owner_files FROM ops.storage_limits") == b"37"
    sql("ALTER TABLE market.versions RENAME COLUMN scan_retry_at TO former")
    failed = subprocess.run([worker, "schema"], env=environment, capture_output=True, timeout=30)
    assert failed.returncode != 0 and postgres.password.encode() not in failed.stderr
    assert sql("SELECT max_owner_files FROM ops.storage_limits") == b"37"
    sql("ALTER TABLE market.versions RENAME COLUMN former TO scan_retry_at")
    sql("ALTER TABLE market.versions RENAME COLUMN delivery TO former_delivery")
    failed = subprocess.run([worker, "schema"], env=environment, capture_output=True, timeout=30)
    assert failed.returncode != 0 and not sql("SELECT attname FROM pg_attribute WHERE attrelid='market.versions'::regclass AND attname='delivery'")
    sql("ALTER TABLE market.versions RENAME COLUMN former_delivery TO delivery")
    sql("ALTER TABLE money.journal DISABLE TRIGGER post_journal")
    failed = subprocess.run([worker, "schema"], env=environment, capture_output=True, timeout=30)
    assert failed.returncode != 0 and postgres.password.encode() not in failed.stderr
    sql("ALTER TABLE money.journal ENABLE TRIGGER post_journal")
    sql("ALTER TABLE ops.role_events DISABLE TRIGGER keep_role_events")
    failed = subprocess.run([worker, "schema"], env=environment, capture_output=True, timeout=30)
    assert failed.returncode != 0 and postgres.password.encode() not in failed.stderr
    sql("ALTER TABLE ops.role_events ENABLE TRIGGER keep_role_events")
    sql("UPDATE ops.storage_limits SET max_owner_files = 128")
    print("PASS concurrent schema initialization, preserved quota and incomplete schema refusal", flush=True)


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Pass the absolute directory containing PostgreSQL initdb, postgres and pg_ctl.")
    binaries = Path(sys.argv[1]).resolve()
    print(run([native_path(binaries, "postgres"), "--version"]).decode().strip(), flush=True)
    temp_root = os.environ.get("RUNNER_TEMP") if WINDOWS else None
    with TemporaryDirectory(prefix="nexus-accounts-", dir=temp_root) as directory:
        base = Path(directory)
        postgres = NativePostgres(base, binaries)
        print("PASS disposable cluster initialized", flush=True)
        mailbox = base / "mail"
        environment = dict(os.environ, NEXUS_DATABASE_URL=postgres.dsn, NEXUS_MAILBOX_DIR=str(mailbox))
        # Reserve the HTTP port independently of PostgreSQL.
        port = free_port()
        if port == postgres.port:
            port = free_port()
        launcher = ["cmd.exe", "/d", "/c", "startup.cmd"] if WINDOWS else ["./startup.sh"]

        failed = subprocess.run(launcher + ["schema"], cwd=ROOT, env=environment, capture_output=True, timeout=30)
        assert failed.returncode != 0
        assert b"PostgreSQL" in failed.stderr and postgres.password.encode() not in failed.stderr
        print("PASS database unavailable is diagnosed without exposing credentials", flush=True)

        try:
            postgres.start()
            print("PASS native PostgreSQL started with an ordinary database owner", flush=True)
            target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
            if not target.is_absolute():
                target = ROOT / "source" / target
            worker = target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")
            verify_schema(postgres, worker, environment)
            run(launcher + ["schema"], cwd=ROOT, env=environment)
            sandbox_checks(worker, base)
            test_environment = dict(
                environment, NEXUS_TEST_DATABASE_URL=postgres.dsn,
                NEXUS_TEST_STORAGE_DIR=str(base / "scan-test-objects"),
                NEXUS_TEST_WORKER_PATH=str(worker),
            )
            cargo = "cargo.exe" if WINDOWS else "cargo"
            run([cargo, "test", "--locked", "-p", "nexus-foundation"], cwd=ROOT / "source",
                env=test_environment, timeout=180)
            run([cargo, "test", "--locked", "-p", "nexus-money", "--lib"], cwd=ROOT / "source", env=test_environment, timeout=180)
            output = run([cargo, "test", "--locked", "-p", "nexus-money", "--test", "ledger", "--", "--ignored"],
                cwd=ROOT / "source", env=test_environment, timeout=180)
            assert b"test result: ok. 1 passed" in output
            print("PASS Mock sale, fee, replay, rollback, concurrent compensation and rebuilt balances", flush=True)
            run([cargo, "test", "--locked", "--test", "session_transactions"],
                cwd=ROOT / "source", env=test_environment, timeout=180)
            for case in ("storage_retry", "worker_timeout", "protected_upload"):
                output = run([cargo, "test", "--locked", "--bin", "nexus-hub", case],
                             cwd=ROOT / "source", env=test_environment, timeout=180)
                assert re.search(rb"test result: ok\. [1-9][0-9]* passed", output), case
            print("PASS session revocation, concurrent quota, actual storage retry and publication queue", flush=True)
            with site(port, environment, base / "app.log"):
                cookies = first_run(port, mailbox)
                verify_pages(postgres, port, cookies)
                verify_administration(postgres, port, cookies, worker, environment)
            postgres.stop()
            postgres.start()
            with site(port, environment, base / "restarted.log"):
                after_restart(port, cookies)
                assert postgres.sql("SELECT count(*) FROM money.journal") == b"4"
                assert postgres.sql("""
                    SELECT count(*) FROM money.rebuilt_balances r LEFT JOIN money.balance_snapshots s USING(account_id)
                    WHERE r.revision <> COALESCE(s.revision,0) OR r.amount_minor <> COALESCE(s.amount_minor,0)
                """) == b"0"
                print("PASS Mock ledger restored after PostgreSQL and application restart", flush=True)
        finally:
            postgres.stop()


if __name__ == "__main__":
    main()
