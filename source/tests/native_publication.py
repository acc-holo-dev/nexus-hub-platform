"""Verify the MTA publication flow with separate author, moderator and guest clients."""
from contextlib import contextmanager
from http.client import HTTPConnection
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory, TemporaryFile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo
import base64
import os
import random
import re
import secrets
import socketserver
import subprocess
import sys
import threading
import time
import uuid

from native_accounts import (
    ROOT, WINDOWS, Client, NativePostgres, csrf, free_port, login, register, run, site,
)

TITLE = "Первый бесплатный ресурс MTA"


@contextmanager
def exposed_acl(path):
    # Только одноразовые данные этого сценария. SID не зависит от языка ОС.
    run(["icacls", str(path), "/grant", "*S-1-1-0:(R)"])
    try:
        yield
    finally:
        run(["icacls", str(path), "/remove:g", "*S-1-1-0"])


def server_binary():
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "source" / "target"))
    if not target.is_absolute():
        target = ROOT / "source" / target
    return target / "debug" / ("nexus-hub.exe" if WINDOWS else "nexus-hub")


def check_policy(environment):
    binary = server_binary()
    for policy in ("required", "", "unexpected"):
        result = subprocess.run(
            [binary, "serve"], cwd=ROOT, timeout=10, capture_output=True,
            env=dict(environment, NEXUS_ANTIVIRUS_POLICY=policy, NEXUS_LISTEN="127.0.0.1:0"),
        )
        assert result.returncode != 0 and b"NEXUS_ANTIVIRUS_POLICY" in result.stderr
        assert b"NEXUS HUB listening" not in result.stdout
        assert not Path(environment["NEXUS_STORAGE_DIR"]).exists()
    print("PASS required, empty and unknown antivirus policies prevent startup", flush=True)


def rescan(environment, public, version, payload):
    class Scanner(socketserver.StreamRequestHandler):
        def handle(self):
            self.request.settimeout(4)
            if self.rfile.read(1) != b"z":
                return
            cmd = self.rfile.read(8)
            if cmd == b"VERSION\0":
                stamp = time.asctime(time.gmtime(time.time() - self.server.age))
                self.wfile.write(f"ClamAV 1.4.0/12345/{stamp}\0".encode())
                return
            assert cmd == b"INSTREAM" and self.rfile.read(1) == b"\0"
            data = bytearray()
            while size := int.from_bytes(self.rfile.read(4), "big"):
                data.extend(self.rfile.read(size))
            self.server.last = bytes(data)
            self.wfile.write(self.server.reply)

    with socketserver.TCPServer(("127.0.0.1", 0), Scanner) as scanner:
        scanner.age = 60
        scanner.reply = b"stream: OK\0"
        threading.Thread(target=scanner.serve_forever, daemon=True).start()
        port = free_port()
        env = dict(environment, NEXUS_ANTIVIRUS_POLICY="required",
                   NEXUS_CLAMD_ADDR=f"127.0.0.1:{scanner.server_address[1]}")
        try:
            with site(port, env, Path(environment["NEXUS_STORAGE_DIR"]).parent / "required.log"):
                client = Client(port)
                path = public + "/download"
                headers, body = http_bytes(client, "GET", path, 200)
                assert scanner.last == body == payload
                assert headers["X-Nexus-Antivirus"] == "clamav-no-detection"
                for scanner.reply in (b"stream: ERROR\0", b"stream: OK"):
                    http_bytes(client, "GET", path, 503)
                scanner.reply = b"stream: OK\0"
                for scanner.age in (72 * 3600, -3600):
                    http_bytes(client, "HEAD", f"/files/{version}", 503)
                scanner.age = 60
                assert http_bytes(client, "GET", path, 200)[1] == payload
                scanner.reply = b"stream: test FOUND\0"
                time.sleep(4)
                scanner.reply = b"stream: OK\0"
                http_bytes(client, "GET", path, 503)
        finally:
            scanner.shutdown()
    print("PASS ClamAV protocol fixture, rescan, detection, errors, database age and recovery", flush=True)


def zip_fixture(valid, seed=6):
    target = BytesIO()
    with ZipFile(target, "w", compression=ZIP_DEFLATED) as archive:
        if valid:
            archive.writestr("meta.xml", '<meta><script src="client.lua" type="client" /></meta>')
        # Объём выше обычного лимита HTML-формы проверяет отдельный лимит ZIP.
        archive.writestr("client.lua", "-- " + random.Random(seed).randbytes(18000).hex() + "\n")
    return target.getvalue()


def http_bytes(client, method, path, status, data=None, headers=None):
    request_headers = dict(headers or {})
    if client.cookies:
        request_headers["Cookie"] = "; ".join(f"{key}={value}" for key, value in client.cookies.items())
    connection = HTTPConnection("127.0.0.1", client.port, timeout=15)
    try:
        connection.request(method, path, data, request_headers)
        response = connection.getresponse()
        payload = response.read()
        assert response.status == status, (method, path, response.status, status)
        assert response.getheader("Cache-Control") == "no-store"
        return response.headers, payload
    finally:
        connection.close()


def upload(client, draft, archive, expected=303, paid=False, cover=None, label=None, changelog=None):
    boundary = secrets.token_hex(18)
    body = (
        f'--{boundary}\r\nContent-Disposition: form-data; name="csrf"\r\n\r\n'
        f'{csrf(client, draft)}\r\n'
        f'--{boundary}\r\nContent-Disposition: form-data; name="archive"; filename="mta.zip"\r\n'
        'Content-Type: application/zip\r\n\r\n'
    ).encode() + archive + f"\r\n--{boundary}--\r\n".encode()
    if cover is not None:
        end = f"\r\n--{boundary}--\r\n".encode()
        part = f'\r\n--{boundary}\r\nContent-Disposition: form-data; name="cover"; filename="cover.png"\r\nContent-Type: image/png\r\n\r\n'
        for image in (cover if isinstance(cover,list) else [cover]):
            body = body.removesuffix(end) + part.encode() + image + end
    for name,value in (("label",label),("changelog",changelog)):
        if value is not None:
            end=f"\r\n--{boundary}--\r\n".encode()
            part=f'\r\n--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n'
            body=body.removesuffix(end)+part.encode()+value.encode()+end
    headers, _ = http_bytes(
        client, "POST", draft + ("/mock-versions" if paid else "/versions"), expected, body,
        {"Content-Type": f"multipart/form-data; boundary={boundary}", "Origin": f"http://127.0.0.1:{client.port}"},
    )
    if expected != 303:
        return None
    location = headers["Location"]
    assert re.fullmatch(re.escape(draft) + r"#version-([a-f0-9-]{36})", location)
    return location.split("#version-")[1]


def wait_state(author, draft, version, state):
    for _ in range(60):
        page = author.get(draft)
        if f'id="version-{version}" data-state="{state}"' in page:
            return page
        time.sleep(0.25)
    raise AssertionError(f"Version did not reach {state}")


def hidden(guest, public, version):
    assert TITLE not in guest.get("/market")
    http_bytes(guest, "GET", f"/covers/{version}", 404)
    http_bytes(guest, "GET", f"/covers/{version}/2", 404)
    guest.get(public, 404)
    guest.get(public + "/download", 404)
    http_bytes(guest, "HEAD", public + "/download", 404)
    http_bytes(guest, "HEAD", f"/files/{version}", 404)
    guest.get(f"/files/{version}", 404)


def slow_uploads_release_slots(author, draft, objects):
    token = csrf(author, draft)
    before = set(objects.glob("*.zip")) if objects.exists() else set()
    connections = []
    stop = threading.Event()
    trickle = None
    try:
        for _ in range(4):
            boundary = secrets.token_hex(18)
            partial = (f'--{boundary}\r\nContent-Disposition: form-data; name="csrf"\r\n\r\n'
                       f'{token}\r\n--{boundary}\r\n'
                       'Content-Disposition: form-data; name="archive"; filename="mta.zip"\r\n'
                       'Content-Type: application/zip\r\n\r\nP').encode()
            connection = HTTPConnection("127.0.0.1", author.port, timeout=75)
            connections.append(connection)
            connection.putrequest("POST", draft + "/versions")
            connection.putheader("Content-Type", f"multipart/form-data; boundary={boundary}")
            connection.putheader("Content-Length", str(len(partial) + 4096))
            connection.putheader("Cookie", "; ".join(f"{key}={value}" for key, value in author.cookies.items()))
            connection.putheader("Origin", f"http://127.0.0.1:{author.port}")
            connection.endheaders()
            connection.send(partial)
        # Один клиент продолжает слать данные: срок должен быть общим, а не idle timeout.
        def send_trickle():
            while not stop.wait(2):
                try:
                    connections[0].send(b"x")
                except OSError:
                    return
        trickle = threading.Thread(target=send_trickle, daemon=True)
        trickle.start()
        time.sleep(2)
        upload(author, draft, zip_fixture(valid=True), expected=429)
        for connection in connections:
            response = connection.getresponse()
            assert response.status == 408, response.status
            response.read()
        assert set(objects.glob("*.zip")) == before
    finally:
        stop.set()
        if trickle:
            trickle.join(timeout=5)
        for connection in connections:
            connection.close()
    print("PASS stalled uploads time out, release transfer slots and leave no files", flush=True)


def publish(port, mailbox, environment, postgres):
    author, moderator, guest = (Client(port) for _ in range(3))
    register(author, "alice", mailbox)
    register(moderator, "bob", mailbox)
    login(author, "alice")
    login(moderator, "bob")
    guest.request("GET", "/author/resources", 303)
    moderator.get("/admin/moderation", 403)

    launcher = ["cmd.exe", "/d", "/c", "startup.cmd"] if WINDOWS else ["./startup.sh"]
    run(launcher + ["moderator", "grant", "bob"], cwd=ROOT, env=environment)
    draft = author.post("/author/resources", {
        "title": TITLE, "category":"scripts", "description": "Сценарий публикации без регистрации у гостя.",
        "csrf": csrf(author, "/author/resources"),
    })
    assert draft.startswith("/author/resources/")
    resource_id = draft.rsplit("/", 1)[1]
    public = f"/resources/{resource_id}"
    assert TITLE not in guest.get("/market")
    guest.get(public, 404)
    moderator.get(draft, 404)

    slow_uploads_release_slots(author, draft, Path(environment["NEXUS_STORAGE_DIR"]))

    invalid = upload(author, draft, zip_fixture(valid=False))
    assert "meta.xml" in wait_state(author, draft, invalid, "rejected")
    hidden(guest, public, invalid)

    # Отдельные архивы проходят обычный HTTP-карантин и проверку CRC.
    def archive_with(entries):
        result = BytesIO()
        with ZipFile(result, "w", compression=ZIP_DEFLATED) as archive:
            for name, value in entries:
                archive.writestr(name, value)
        return result.getvalue()

    meta = '<meta><script src="client.lua" type="client" /></meta>'
    unsafe_archives = [
        archive_with([("meta.xml", meta), ("client.lua", "print(1)"), ("../escape.lua", "x")]),
        archive_with([("meta.xml", meta), ("client.lua", "print(1)"), ("CLIENT.lua", "x")]),
        archive_with([("meta.xml", meta), ("client.lua", "print(1)"), ("sub/file.exe", "x")]),
        archive_with([("meta.xml", '<!DOCTYPE meta [<!ENTITY x "x">]><meta>&x;</meta>')]),
        archive_with([("meta.xml", meta), ("client.lua", "print(1)"), ("nested.zip", "PK")]),
    ]
    symlink = BytesIO()
    with ZipFile(symlink, "w", compression=ZIP_DEFLATED) as archive:
        archive.writestr("meta.xml", meta)
        archive.writestr("client.lua", "print(1)")
        link = ZipInfo("link.lua")
        link.create_system = 3
        link.external_attr = (0o120777 << 16)
        archive.writestr(link, "../outside")
    unsafe_archives.append(symlink.getvalue())
    unsafe_archives.append(archive_with(
        [("meta.xml", "<meta />")] + [(f"f{index}.lua", "x") for index in range(256)]
    ))
    broken = bytearray(zip_fixture(valid=True))
    with ZipFile(BytesIO(broken)) as archive:
        entry = archive.getinfo("client.lua")
        offset = entry.header_offset
        name_size = int.from_bytes(broken[offset + 26:offset + 28], "little")
        extra_size = int.from_bytes(broken[offset + 28:offset + 30], "little")
        broken[offset + 30 + name_size + extra_size + entry.compress_size // 2] ^= 1
    unsafe_archives.append(bytes(broken))
    for payload in unsafe_archives:
        rejected = upload(author, draft, payload)
        wait_state(author, draft, rejected, "rejected")
        hidden(guest, public, rejected)
    print("PASS ZIP traversal, duplicate case, restricted extensions, XML DTD and corrupted archive rejected", flush=True)

    decision = {"decision": "approve", "reason": "Проверка арбитра", "csrf": csrf(moderator, "/cabinet")}
    moderator.post(f"/admin/moderation/{invalid}/decision", decision, 409)

    payload = zip_fixture(valid=True)
    assert len(payload) > 16 * 1024
    # На достигнутой квоте HTTP не создаёт ещё один файл.
    cargo = "cargo.exe" if WINDOWS else "cargo"
    objects = Path(environment["NEXUS_STORAGE_DIR"])
    current = len(list(objects.glob("*.zip")))
    quota_env = dict(environment, NEXUS_TEST_DATABASE_URL=environment["NEXUS_DATABASE_URL"],
                     NEXUS_TEST_QUOTA_MAX_FILES=str(current))
    run([cargo, "test", "--locked", "--test", "quota_fixture"],
        cwd=ROOT / "source", env=quota_env, timeout=180)
    upload(author, draft, payload, expected=409)
    assert len(list(objects.glob("*.zip"))) == current
    quota_env["NEXUS_TEST_QUOTA_MAX_FILES"] = "128"
    run([cargo, "test", "--locked", "--test", "quota_fixture"],
        cwd=ROOT / "source", env=quota_env, timeout=180)
    if os.environ.get("NEXUS_TEST_VOLUME"):
        volume = objects.parent
        assert volume.is_mount() and volume.stat().st_dev != volume.parent.stat().st_dev
        stats = os.statvfs(volume)
        assert stats.f_blocks * stats.f_frsize == 8 * 1024 * 1024
        before = {p.name: p.read_bytes() for p in objects.glob("*.zip")}
        with TemporaryFile(dir=volume) as fill:
            os.posix_fallocate(fill.fileno(), 0, (stats.f_bavail - 1) * stats.f_frsize)
            assert os.statvfs(volume).f_bavail == 1
            upload(author, draft, payload, expected=503)
            assert {p.name: p.read_bytes() for p in objects.glob("*.zip")} == before
            assert os.statvfs(volume).f_bavail == 1
        print("PASS partial ZIP write on 8 MiB tmpfs, rollback and old bytes preserved", flush=True)
    upload(author, draft, payload, expected=422, cover=b"<svg/>")
    upload(author, draft, payload, expected=422, cover=b"x" * (3 * 1024 * 1024 + 1))
    png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
    upload(author,draft,payload,expected=422,cover=[png]*5)
    upload(author,draft,payload,expected=422,label="неверно")
    version = upload(author, draft, payload, cover=[png,png],label="1.0.0",changelog="Первый выпуск")
    pending = wait_state(author, draft, version, "pending_review")
    headers, preview = http_bytes(moderator, "GET", f"/covers/{version}", 200)
    assert headers["Content-Type"] == "image/jpeg" and preview.startswith(bytes.fromhex("ffd8"))
    assert http_bytes(moderator,"GET",f"/covers/{version}/2",200)[1] == preview
    http_bytes(author, "GET", f"/covers/{version}", 404)
    assert "Структура ZIP проверена" in pending and "антивирусная проверка не выполняется" in pending
    assert "антивирусная проверка не выполняется" in moderator.get("/admin/moderation")
    hidden(guest, public, version)
    assert TITLE in moderator.get("/admin/moderation")
    author.post(f"/admin/moderation/{version}/decision", dict(decision, csrf=csrf(author, draft)), 403)
    author.get(f"/admin/moderation/{version}/archive", 403)
    run(launcher + ["moderator", "grant", "alice"], cwd=ROOT, env=environment)
    author.post(f"/admin/moderation/{version}/decision", dict(decision, csrf=csrf(author, draft)), 403)
    author.get(f"/admin/moderation/{version}/archive", 404)
    run(launcher + ["moderator", "revoke", "alice"], cwd=ROOT, env=environment)
    moderator.get(f"/author/resources/{resource_id}", 404)
    review_headers, review_copy = http_bytes(moderator, "GET", f"/admin/moderation/{version}/archive", 200)
    assert review_copy == payload and review_headers["X-Nexus-Antivirus"] == "not-scanned"
    stored = Path(environment["NEXUS_STORAGE_DIR"]) / f"{version}.zip"
    audit = launcher + ["storage", "audit"]
    if WINDOWS:
        with exposed_acl(objects):
            startup = subprocess.run(
                [server_binary(), "serve"], cwd=ROOT, timeout=10, capture_output=True,
                env=dict(environment, NEXUS_LISTEN="127.0.0.1:0"),
            )
            assert startup.returncode != 0 and b"Windows ACL" in startup.stderr
            failure = subprocess.run(audit, cwd=ROOT, env=environment, capture_output=True, timeout=60)
            assert failure.returncode != 0 and b"Windows ACL" in failure.stderr
            before = set(objects.iterdir())
            upload(author, draft, payload, expected=503)
            assert set(objects.iterdir()) == before
        with exposed_acl(stored):
            failure = subprocess.run(audit, cwd=ROOT, env=environment, capture_output=True, timeout=60)
            assert failure.returncode != 0 and b"Windows ACL" in failure.stderr
            moderator.get(f"/admin/moderation/{version}/archive", 503)
            moderator.post(f"/admin/moderation/{version}/decision", decision, 503)
            hidden(guest, public, version)
            assert stored.read_bytes() == payload
        print("PASS Windows refuses broad directory and object ACLs without changing ZIP", flush=True)
    output = run(audit, cwd=ROOT, env=environment)
    assert b"missing=0 orphan=0 size_mismatch=0 unexpected=0" in output
    assert b"hash_mismatch=0" in output
    run(audit + ["--strict"], cwd=ROOT, env=environment)
    stage = objects.parent / "isolated-objects"
    assert stage.is_dir()

    def isolate(object_id, directory):
        return subprocess.run(launcher + ["storage", "isolate", object_id, str(directory)],
                              cwd=ROOT, env=environment, capture_output=True, timeout=60)

    # Зарегистрированную версию перемещать нельзя.
    denied = isolate(version, stage)
    assert denied.returncode != 0 and stored.read_bytes() == payload
    assert not (stage / f"{version}.zip").exists()
    orphan_id = str(uuid.uuid4())
    orphan = objects / f"{orphan_id}.zip"
    extra = objects / "unexpected-directory"
    backup = objects.parent / "audit-backup.zip"
    stored.rename(backup)
    orphan.write_bytes(b"orphan data")
    extra.mkdir(mode=0o700)
    try:
        output = run(audit, cwd=ROOT, env=environment)
        assert b"missing=1 orphan=1 size_mismatch=0 unexpected=1" in output
        strict = subprocess.run(audit + ["--strict"], cwd=ROOT, env=environment, capture_output=True, timeout=60)
        assert strict.returncode != 0 and b"missing=1 orphan=1" in strict.stdout
        assert f"missing {version}".encode() in output
        assert f"orphan {orphan_id}".encode() in output
        assert backup.read_bytes() == payload and orphan.read_bytes() == b"orphan data"
        target = stage / f"{orphan_id}.zip"
        target.write_bytes(b"existing")
        denied = isolate(orphan_id, stage)
        assert denied.returncode != 0 and target.read_bytes() == b"existing"
        assert orphan.read_bytes() == b"orphan data"
        target.unlink()
        if WINDOWS:
            with exposed_acl(stage):
                denied = isolate(orphan_id, stage)
                assert denied.returncode != 0 and b"Windows ACL" in denied.stderr
                assert not target.exists() and orphan.read_bytes() == b"orphan data"
        denied = isolate(orphan_id, extra)
        assert denied.returncode != 0 and orphan.read_bytes() == b"orphan data"
        if not WINDOWS:
            symlink_id = str(uuid.uuid4())
            symlink = objects / f"{symlink_id}.zip"
            symlink.symlink_to(orphan)
            try:
                denied = isolate(symlink_id, stage)
                assert denied.returncode != 0 and symlink.is_symlink()
                assert orphan.read_bytes() == b"orphan data"
            finally:
                symlink.unlink()
        result = isolate(orphan_id, stage)
        assert result.returncode == 0 and f"isolated {orphan_id}".encode() in result.stdout, result.stderr
        assert not orphan.exists() and target.read_bytes() == b"orphan data"
        result = isolate(orphan_id, stage)
        assert result.returncode != 0 and target.read_bytes() == b"orphan data"
    finally:
        extra.rmdir()
        if orphan.exists():
            orphan.unlink()
        for saved in stage.iterdir():
            saved.unlink()
        stage.rmdir()
        backup.rename(stored)
    print("PASS isolation preserves bytes and refuses registered files, links and collisions", flush=True)
    stored.write_bytes(payload[:-1])
    output = run(audit, cwd=ROOT, env=environment)
    assert b"missing=0 orphan=0 size_mismatch=1 unexpected=0" in output
    assert f"size_mismatch {version}".encode() in output
    stored.write_bytes(payload)
    damaged = payload[:-1] + bytes([payload[-1] ^ 1])
    stored.write_bytes(damaged)
    output = run(audit, cwd=ROOT, env=environment)
    assert b"missing=0 orphan=0 size_mismatch=0 unexpected=0" in output
    assert b"hash_mismatch=1" in output
    assert f"hash_mismatch {version}".encode() in output
    assert stored.read_bytes() == damaged
    stored.write_bytes(payload)
    if not WINDOWS:
        os.chmod(stored, 0)
        try:
            failure = subprocess.run(audit, cwd=ROOT, env=environment, capture_output=True, timeout=60)
            assert failure.returncode != 0 and b"hash_mismatch=" not in failure.stdout
        finally:
            os.chmod(stored, 0o600)
    absent = objects.parent / "missing-audit-directory"
    failure = subprocess.run(audit, cwd=ROOT, env=dict(environment, NEXUS_STORAGE_DIR=str(absent)),
                             capture_output=True, timeout=60)
    assert failure.returncode != 0 and not absent.exists()
    print("PASS storage audit detects size and same-size corruption without modifying files", flush=True)
    # Модератор не должен публиковать повреждённый или пропавший объект.
    stored.write_bytes(payload[:-1] + bytes([payload[-1] ^ 1]))
    moderator.post(f"/admin/moderation/{version}/decision", decision, 503)
    hidden(guest, public, version)
    assert TITLE in moderator.get("/admin/moderation")
    stored.unlink()
    moderator.post(f"/admin/moderation/{version}/decision", decision, 503)
    hidden(guest, public, version)
    stored.write_bytes(payload)
    assert moderator.post(f"/admin/moderation/{version}/decision", decision) == "/admin/moderation"
    assert TITLE in guest.get("/market")
    assert f"/covers/{version}" in guest.get(public)
    assert http_bytes(guest, "GET", f"/covers/{version}", 200)[1] == preview
    assert TITLE in guest.get("/market?q=mta&sort=old&category=scripts")
    assert "1.0.0" in guest.get(public) and "Первый выпуск" in guest.get(public)
    before=postgres.sql(f"SELECT coalesce((SELECT total FROM market.download_totals WHERE version_id='{version}'),0)")
    http_bytes(guest,"HEAD",public+"/download",200)
    assert postgres.sql(f"SELECT coalesce((SELECT total FROM market.download_totals WHERE version_id='{version}'),0)")==before
    http_bytes(guest,"GET",public+"/download",200)
    assert int(postgres.sql(f"SELECT total FROM market.download_totals WHERE version_id='{version}'"))==int(before)+1
    edit={"title":"Обновлённый MTA","description":"Новые данные","category":"maps","csrf":csrf(author,draft)}
    moderator.post(draft,dict(edit,csrf=csrf(moderator,"/author/resources")),404)
    author.post(draft,dict(edit,csrf="invalid"),403)
    author.post(draft,edit)
    assert "Обновлённый MTA" in author.get(draft)
    assert TITLE in guest.get(public) and "Обновлённый MTA" not in guest.get(public)

    assert TITLE not in guest.get("/market?category=maps")
    assert TITLE in guest.get("/profile/alice")
    assert http_bytes(guest,"GET",f"/covers/{version}/2",200)[1] == preview
    assert "Текущая версия" in guest.get(public)
    assert TITLE not in guest.get("/market?q=%25")
    print("PASS normalized cover, moderation, search and public card", flush=True)
    assert TITLE in guest.get("/")
    http_bytes(guest, "HEAD", public + "/download", 200)
    # Сначала доказываем запрет даже для старой сборки. Затем на одноразовой БД
    # моделируем будущий этап с публикацией по праву и проверяем сами HTTP-фильтры.
    postgres.sql(f"""
        ALTER TABLE market.versions DISABLE TRIGGER keep_delivery;
        DO $$ BEGIN
          UPDATE market.versions SET delivery='entitled' WHERE id='{version}';
          RAISE EXCEPTION 'missing publication guard';
        EXCEPTION WHEN check_violation THEN NULL;
        END $$;
        ALTER TABLE market.versions DROP CONSTRAINT publication_free_only;
        UPDATE market.versions SET delivery='entitled' WHERE id='{version}';
    """)
    for client in (guest, author, moderator):
        hidden(client, public, version)
        assert TITLE not in client.get("/")
    postgres.sql(f"""
        ALTER TABLE market.versions DROP CONSTRAINT versions_delivery;
        UPDATE market.versions SET delivery='unknown' WHERE id='{version}';
    """)
    hidden(guest, public, version)
    postgres.sql(f"""
        UPDATE market.versions SET delivery='free' WHERE id='{version}';
        ALTER TABLE market.versions ADD CONSTRAINT versions_delivery
          CHECK (delivery IN ('free','entitled'));
        ALTER TABLE market.versions ENABLE TRIGGER keep_delivery;
        ALTER TABLE market.versions ADD CONSTRAINT publication_free_only
          CHECK (state <> 'published' OR delivery = 'free');
    """)
    print("PASS non-free version hidden from both download routes, home, catalog and card", flush=True)
    card = guest.get(public)
    assert TITLE in card and "антивирусная проверка не выполняется" in card
    if WINDOWS:
        with exposed_acl(stored):
            http_bytes(guest, "GET", public + "/download", 503)
            http_bytes(guest, "HEAD", f"/files/{version}", 503)
        print("PASS Windows ACL change blocks guest GET and HEAD until restored", flush=True)
    headers, downloaded = http_bytes(guest, "GET", public + "/download", 200)
    assert downloaded == payload and headers["X-Nexus-Antivirus"] == "not-scanned"
    assert headers["Content-Type"] == "application/zip"
    assert headers["Content-Disposition"].startswith("attachment;")
    assert http_bytes(guest, "GET", f"/files/{version}", 200)[1] == payload
    headers, body = http_bytes(guest, "HEAD", f"/files/{version}", 200)
    assert headers["X-Nexus-Antivirus"] == "not-scanned" and body == b""
    print("PASS draft, invalid ZIP rejected, valid ZIP checked, moderator approved, guest downloaded byte-identical ZIP", flush=True)

    run([cargo, "test", "--locked", "--test", "quota_fixture"],
        cwd=ROOT / "source", env=dict(quota_env, NEXUS_TEST_CATALOG_LOCK="1"), timeout=60)
    print("PASS catalog lock excludes another connection and releases after rollback", flush=True)
    rescan(environment, public, version, payload)
    revoke = f"/author/versions/{version}/revoke"
    moderator.post(revoke, {"reason": "Чужой ресурс", "csrf": csrf(moderator, "/cabinet")}, 404)
    assert author.post(revoke, {"reason": "Отозвана автором", "csrf": csrf(author, draft)}) == draft
    wait_state(author, draft, version, "revoked")
    hidden(guest, public, version)
    assert TITLE not in guest.get("/profile/alice")
    replacement=upload(author,draft,zip_fixture(True,seed=701),cover=[png,png],label="1.1.0",changelog="Обновление карты")
    wait_state(author,draft,replacement,"pending_review")
    assert "Обновлённый MTA" in moderator.get("/admin/moderation")
    author.post(draft,dict(edit,title="Следующий черновик"))
    assert "Следующий черновик" not in moderator.get("/admin/moderation")
    moderator.post(f"/admin/moderation/{replacement}/decision",decision)
    history=guest.get(public)
    assert "Обновлённый MTA" in history and "Следующий черновик" not in history
    assert "1.1.0" in history and "Обновление карты" in history
    assert "Обновлённый MTA" in guest.get("/market?category=maps")

    assert "Текущая версия" in history and "Архивная · недоступна" in history
    http_bytes(guest,"GET",f"/covers/{version}/2",404)
    http_bytes(guest,"GET",f"/files/{version}",404)
    author.post(f"/author/versions/{replacement}/revoke",{"reason":"Проверка истории","csrf":csrf(author,draft)})
    hidden(guest,public,replacement)
    print("PASS author draft, immutable moderation snapshot, version notes, GET-only statistics and withdrawal", flush=True)
    return (public, draft, version, author.cookies)


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Pass the directory containing native PostgreSQL binaries.")
    with TemporaryDirectory(prefix="nexus-publication-", dir=os.environ.get("RUNNER_TEMP") if WINDOWS else None) as directory:
        base = Path(directory)
        postgres = NativePostgres(base, Path(sys.argv[1]).resolve())
        volume = Path(os.environ.get("NEXUS_TEST_VOLUME", base))
        mailbox = base / "mail"
        environment = dict(
            os.environ, NEXUS_DATABASE_URL=postgres.dsn,
            NEXUS_MAILBOX_DIR=str(mailbox), NEXUS_STORAGE_DIR=str(volume / "objects"),
        )
        port = free_port()
        while port == postgres.port:
            port = free_port()
        try:
            postgres.start()
            check_policy(environment)
            environment["NEXUS_ANTIVIRUS_POLICY"] = "local-structural"
            # Создаём отдельную приватную папку тем же кодом, что и хранилище.
            staging = dict(environment, NEXUS_STORAGE_DIR=str(volume / "isolated-objects"))
            with site(free_port(), staging, base / "staging.log"):
                pass
            with site(port, environment, base / "application.log"):
                public, draft, version, cookies = publish(port, mailbox, environment, postgres)
            # Проверяем разбор ложного срабатывания без удаления журнала.
            cargo = "cargo.exe" if WINDOWS else "cargo"
            review_environment = dict(environment, NEXUS_TEST_DATABASE_URL=postgres.dsn,
                                       NEXUS_TEST_REVIEW="1")
            run([cargo, "test", "--locked", "--test", "quota_fixture"],
                cwd=ROOT / "source", env=review_environment, timeout=180)
            postgres.stop()
            postgres.start()
            with site(port, environment, base / "restarted.log"):
                hidden(Client(port), public, version)
                wait_state(Client(port, cookies), draft, version, "revoked")
                assert (volume / "objects" / f"{version}.zip").is_file()
            print("PASS antivirus review on existing data, restart and revoked ZIP remains private", flush=True)
        finally:
            postgres.stop()


if __name__ == "__main__":
    main()
    launcher = ["cmd.exe", "/d", "/c", "startup.cmd"] if WINDOWS else ["./startup.sh"]
    demo = launcher + ["finance-demo", sys.argv[1]]
    refused = subprocess.run(demo, cwd=ROOT, env=dict(os.environ, NEXUS_DATABASE_URL="ordinary"),
                             capture_output=True, timeout=15)
    if not refused.returncode or b"Only disposable" not in refused.stderr:
        raise RuntimeError("Demo must reject external databases")
    subprocess.run(demo, cwd=ROOT, check=True)
