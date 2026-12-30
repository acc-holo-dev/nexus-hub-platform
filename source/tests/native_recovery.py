"""Linux only. Run against a new disposable PostgreSQL cluster and bounded tmpfs."""
import os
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
    report = run([binary, "storage", "audit"], env=env)
    assert b"missing=0 orphan=2" in report
    with serve():
        for path in files:
            Client(port).get(f"/files/{path.stem}", 404)
            assert f"orphan {path.stem}".encode() in report
        version = upload(author, draft, payload)
        wait_state(author, draft, version, "pending_review")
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
