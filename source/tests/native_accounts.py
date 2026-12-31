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
            assert response.status == status, (method, urlsplit(path).path, response.status, status)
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
                    Client(port).get("/health/ready")
                    break
                except OSError:
                    time.sleep(0.2)
            else:
                raise RuntimeError("NEXUS HUB readiness timeout")
            yield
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

    payload = dict(display_name="Алиса", bio="<strong>private bio</strong>", csrf=csrf(alice, "/cabinet"))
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

    visible = dict(payload, show_bio="yes", bio="<strong>public bio</strong>")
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
    print("PASS two accounts, explicit confirmation, denied cross-account changes, CSRF, public projection and server-side revoke", flush=True)
    return dict(alice.cookies), dict(bob.cookies), spare_cookie


def after_restart(port, cookie_sets):
    alice, bob, revoked = (Client(port, cookies) for cookies in cookie_sets)
    assert "Алиса" in alice.get("/cabinet")
    assert "bob@example.test" in bob.get("/cabinet")
    assert "public bio" in Client(port).get("/profile/alice")
    assert revoked.request("GET", "/cabinet", 303)[0] == "/login"
    snapshot = dict(alice.cookies)
    assert alice.post("/logout", {"csrf": csrf(alice, "/cabinet")}) == "/"
    assert "nexus_session" not in alice.cookies
    assert Client(port, snapshot).request("GET", "/cabinet", 303)[0] == "/login"
    print("PASS PostgreSQL and application restart, profile/session persistence and logout revocation", flush=True)


def verify_schema(postgres, worker, environment):
    def sql(statement):
        return run([
            native_path(postgres.binary, "psql"), "-XAtqw", "-v", "ON_ERROR_STOP=1",
            "-h", "127.0.0.1", "-p", str(postgres.port), "-U", "nexus_test", "-d", "nexus",
        ], input=statement.encode(), env=dict(environment, PGPASSWORD=postgres.password)).strip()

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
            run([cargo, "test", "--locked", "--test", "session_transactions"],
                cwd=ROOT / "source", env=test_environment, timeout=180)
            for case in ("storage_retry", "worker_timeout", "protected_upload"):
                output = run([cargo, "test", "--locked", "--bin", "nexus-hub", case],
                             cwd=ROOT / "source", env=test_environment, timeout=180)
                assert re.search(rb"test result: ok\. [1-9][0-9]* passed", output), case
            print("PASS session revocation, concurrent quota, actual storage retry and publication queue", flush=True)
            with site(port, environment, base / "app.log"):
                cookies = first_run(port, mailbox)
            postgres.stop()
            postgres.start()
            with site(port, environment, base / "restarted.log"):
                after_restart(port, cookies)
        finally:
            postgres.stop()


if __name__ == "__main__":
    main()
