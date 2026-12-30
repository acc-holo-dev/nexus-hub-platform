"""Run an isolated clamd with a harmless local signature on a disposable Linux runner."""
import hashlib
import socket
import subprocess
import tempfile
import time
from pathlib import Path
from io import BytesIO
from zipfile import ZipFile

from native_publication import free_port, server_binary

marker = b"NEXUS harmless integration signature " * 20


def scan(port, content):
    with BytesIO() as data:
        with ZipFile(data, "w") as archive:
            archive.writestr("meta.xml", "<meta />")
            archive.writestr("test.txt", content)
        payload = data.getvalue()
    with socket.create_connection(("127.0.0.1", port), timeout=5) as conn:
        conn.sendall(b"zINSTREAM\0" + len(payload).to_bytes(4, "big") + payload + bytes(4))
        return conn.makefile("rb").read(1024)


with tempfile.TemporaryDirectory() as root:
    base = Path(root)
    port = free_port()
    digest = hashlib.sha256(marker).hexdigest()
    (base / "test.hsb").write_text(f"{digest}:{len(marker)}:Nexus.Test\n")
    config = base / "clamd.conf"
    config.write_text(f"Foreground yes\nDatabaseDirectory {base}\nTCPAddr 127.0.0.1\nTCPSocket {port}\nScanArchive yes\n")
    daemon = subprocess.Popen(["/usr/sbin/clamd", "--config-file", str(config)])
    try:
        for _ in range(100):
            assert daemon.poll() is None
            try:
                assert scan(port, b"ordinary test") == b"stream: OK\0"
                break
            except ConnectionRefusedError:
                time.sleep(0.1)
        else:
            raise TimeoutError("clamd startup")
        assert scan(port, marker).endswith(b" FOUND\0")
        import os
        env = dict(os.environ, NEXUS_ANTIVIRUS_POLICY="required", NEXUS_CLAMD_ADDR=f"127.0.0.1:{port}")
        result = subprocess.run([server_binary(), "serve"], env=env, capture_output=True, timeout=15)
        assert result.returncode and b"NEXUS_ANTIVIRUS_POLICY" in result.stderr
        print("PASS ClamAV real daemon, clean ZIP, local signature inside ZIP, undated database refused")
    finally:
        daemon.terminate()
        daemon.wait(timeout=10)
