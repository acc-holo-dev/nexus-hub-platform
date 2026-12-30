"""Linux only. Run against a new disposable PostgreSQL cluster and bounded tmpfs."""
import os
import select
import socket
import socketserver
import threading
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.client import RemoteDisconnected
from pathlib import Path
from tempfile import TemporaryDirectory, TemporaryFile

from native_accounts import Client, NativePostgres, csrf, free_port, login, register, run
from native_publication import server_binary, upload, wait_state, zip_fixture


@contextmanager
def serve():
    with (base / "app.log").open("ab") as log:
        process = subprocess.Popen([binary, "serve"], env=env, stdout=log, stderr=log)
        try:
            for _ in range(150):
                assert process.poll() is None
                try:
                    Client(port).get("/health/ready")
                    break
                except OSError:
                    time.sleep(0.1)
            else:
                raise TimeoutError("startup")
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=15)


def sql(statement):
    return run([str(pg.binary / "psql"), "-XAtqw", "-v", "ON_ERROR_STOP=1",
                "-h", "127.0.0.1", "-p", str(pg.port), "-U", "postgres", "-d", "nexus"],
               input=statement.encode(), env=dict(os.environ, PGPASSWORD=pg.admin_password)).strip()


def trigger(body, deferred=False):
    mode = "CONSTRAINT" if deferred else ""
    timing = "DEFERRABLE INITIALLY DEFERRED" if deferred else ""
    sql(f"""CREATE OR REPLACE FUNCTION public.test_failure() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN {body} RETURN NEW; END; $$;
            CREATE {mode} TRIGGER test_failure AFTER INSERT ON market.versions
            {timing} FOR EACH ROW EXECUTE FUNCTION public.test_failure();""")


def clear():
    sql("DROP TRIGGER test_failure ON market.versions;")
    assert sql("SELECT count(*) FROM market.versions;") == b"0"


class CommitRelay(socketserver.BaseRequestHandler):
    """Only for this disposable loopback cluster. Never log traffic."""
    def handle(self):
        with socket.create_connection(("127.0.0.1", pg.port)) as database:
            database.settimeout(None)
            while True:
                ready, _, _ = select.select([self.request, database], [], [], 30)
                if not ready:
                    return
                for source in ready:
                    data = source.recv(65536)
                    if not data:
                        return
                    if source is database:
                        # PostgreSQL CommandComplete, length 11, COMMIT plus NUL.
                        if self.server.armed.is_set() and b"C\x00\x00\x00\x0bCOMMIT\0" in data:
                            self.server.armed.clear()
                            self.server.dropped.set()
                            return
                        self.request.sendall(data)
                    else:
                        database.sendall(data)


def partial_write(payload):
    before = set(objects.glob("*.zip"))
    (base / "fixture.zip").write_bytes(payload)
    result = subprocess.run(
        ["cargo", "test", "--locked", "--bin", "nexus-hub", "interrupted_zip_fixture",
         "--", "--ignored"], cwd=Path(__file__).resolve().parents[1],
        env=dict(os.environ, NEXUS_TEST_PARTIAL_WRITE=str(objects)),
        capture_output=True, timeout=180,
    )
    assert result.returncode != 0
    partial, = set(objects.glob("*.zip")) - before
    assert partial.read_bytes() == payload[:len(payload) // 2]
    return partial


def lost_ack(author, draft, payload):
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), CommitRelay) as relay:
        relay.daemon_threads = True
        relay.armed = threading.Event()
        relay.dropped = threading.Event()
        threading.Thread(target=relay.serve_forever, daemon=True).start()
        env["NEXUS_DATABASE_URL"] = pg.dsn.replace(
            f":{pg.port}/", f":{relay.server_address[1]}/") + "?sslmode=disable"
        try:
            with serve():
                trigger("PERFORM pg_sleep(2);", deferred=True)
                with ThreadPoolExecutor(1) as executor:
                    request = executor.submit(upload, author, draft, payload, 503)
                    for _ in range(60):
                        if sql("SELECT count(*) FROM pg_stat_activity WHERE usename='nexus_test' AND wait_event='PgSleep';") == b"1":
                            relay.armed.set()
                            break
                        time.sleep(0.02)
                    request.result()
                assert relay.dropped.is_set()
                sql("DROP TRIGGER test_failure ON market.versions;")
                version = sql("SELECT id FROM market.versions;").decode()
                assert (objects / f"{version}.zip").read_bytes() == payload
                assert version.encode() in (base / "app.log").read_bytes()
        finally:
            env["NEXUS_DATABASE_URL"] = pg.dsn
            relay.shutdown()
    pg.stop()
    pg.start()
    return version


def recover():
    payload = zip_fixture(True)
    author = Client(port)
    with serve() as process:
        register(author, "recovery", mailbox)
        login(author, "recovery")
        draft = author.post("/author/resources", {
            "title": "Recovery test", "description": "Disposable test",
            "csrf": csrf(author, "/author/resources"),
        })
        space = volume / "tablespace"
        space.mkdir(mode=0o700)
        sql(f"CREATE TABLESPACE limited LOCATION '{str(space).replace(chr(39), chr(39)*2)}';")
        sql("CREATE TABLE public.pressure (value text) TABLESPACE limited; GRANT INSERT ON public.pressure TO nexus_test;")
        trigger("INSERT INTO public.pressure VALUES (repeat('x', 500));")
        with TemporaryFile(dir=volume) as fill:
            stat = os.statvfs(volume)
            os.posix_fallocate(fill.fileno(), 0, stat.f_bavail * stat.f_frsize)
            assert os.statvfs(volume).f_bavail == 0
            upload(author, draft, payload, expected=503)
        assert b"No space left on device" in pg.log.read_bytes()
        assert not list(objects.glob("*.zip"))
        clear()
        sql("DROP TABLE public.pressure; DROP TABLESPACE limited;")
        print("PASS PostgreSQL tablespace ENOSPC rolled back upload", flush=True)

        trigger("PERFORM pg_terminate_backend(pg_backend_pid());", deferred=True)
        upload(author, draft, payload, expected=503)
        clear()
        assert len(list(objects.glob("*.zip"))) == 1
        print("PASS deferred COMMIT disconnect preserved object", flush=True)

        trigger("PERFORM pg_sleep(30);")
        with ThreadPoolExecutor(1) as executor:
            request = executor.submit(upload, author, draft, payload)
            for _ in range(60):
                if sql("SELECT count(*) FROM pg_stat_activity WHERE usename='nexus_test' AND wait_event='PgSleep';") == b"1":
                    break
                time.sleep(0.1)
            else:
                raise TimeoutError("transaction did not reach trigger")
            process.kill()
            process.wait(timeout=5)
            try:
                request.result()
            except (RemoteDisconnected, ConnectionResetError):
                pass
            else:
                raise AssertionError("upload unexpectedly succeeded")
        sql("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename='nexus_test' AND wait_event='PgSleep';")
        clear()
    pg.stop()
    pg.start()
    files = list(objects.glob("*.zip"))
    assert len(files) == 2 and all(path.read_bytes() == payload for path in files)
    partial = partial_write(payload)
    files.append(partial)
    version = lost_ack(author, draft, payload)
    report = run([binary, "storage", "audit"], env=env)
    assert b"missing=0 orphan=3" in report and b"hash_mismatch=0" in report
    with serve():
        for path in files:
            Client(port).get(f"/files/{path.stem}", 404)
            assert f"orphan {path.stem}".encode() in report
        wait_state(author, draft, version, "pending_review")
        before = set(objects.glob("*.zip"))
        upload(author, draft, payload, expected=409)
        assert before == set(objects.glob("*.zip"))
        print("PASS partial ZIP hidden, successful COMMIT response dropped, restart and duplicate refused", flush=True)
        Client(port).get(f"/files/{version}", 404)
        assert sql("SELECT count(*) FROM market.versions;") == b"1"
    print("PASS SIGKILL before commit, restart, private orphans and retry", flush=True)


volume = Path(os.environ["NEXUS_TEST_VOLUME"])
assert volume.is_mount() and volume.stat().st_dev != volume.parent.stat().st_dev
stats = os.statvfs(volume)
assert stats.f_blocks * stats.f_frsize == 8 * 1024 * 1024
binary = server_binary()
with TemporaryDirectory(prefix="nexus-recovery-") as directory:
    base = Path(directory)
    pg = NativePostgres(base, Path(sys.argv[1]).resolve())
    mailbox, objects = base / "mail", base / "objects"
    try:
        pg.start()
        port = free_port()
        env = dict(os.environ, NEXUS_DATABASE_URL=pg.dsn, NEXUS_LISTEN=f"127.0.0.1:{port}",
                   NEXUS_MAILBOX_DIR=str(mailbox), NEXUS_STORAGE_DIR=str(objects),
                   NEXUS_ANTIVIRUS_POLICY="local-structural")
        recover()
    finally:
        pg.stop()
