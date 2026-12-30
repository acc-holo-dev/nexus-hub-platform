"""Exercise the actual startup gate against fresh official databases."""
import os
import socket
import subprocess
import tempfile
import time
from pathlib import Path
from native_publication import server_binary, free_port

with tempfile.TemporaryDirectory() as root:
    port = free_port()
    config = Path(root) / "clamd.conf"
    config.write_text(f"Foreground yes\nDatabaseDirectory /var/lib/clamav\nTCPAddr 127.0.0.1\nTCPSocket {port}\nOfficialDatabaseOnly yes\nScanArchive yes\nAlertExceedsMax yes\n")
    daemon = subprocess.Popen(["/usr/sbin/clamd", "--config-file", str(config)])
    try:
        for _ in range(120):
            assert daemon.poll() is None
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=10) as conn:
                    conn.sendall(b"zVERSION\0")
                    print(conn.recv(512), flush=True)
                break
            except ConnectionRefusedError:
                time.sleep(1)
        env = dict(os.environ, NEXUS_ANTIVIRUS_POLICY="required", NEXUS_CLAMD_ADDR=f"127.0.0.1:{port}")
        env.pop("NEXUS_MAILBOX_DIR", None)
        result = subprocess.run([server_binary(), "serve"], env=env, capture_output=True, timeout=20)
        # Следующий барьер запуска срабатывает только после успешной проверки ClamAV.
        assert result.returncode and b"NEXUS_MAILBOX_DIR" in result.stderr, result.stderr
        print("PASS ClamAV official database and application startup scan")
    finally:
        daemon.terminate()
        daemon.wait(timeout=20)
