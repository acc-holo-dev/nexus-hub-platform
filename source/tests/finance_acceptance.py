"""Приёмка на одноразовой холодной копии без подключения к рабочей базе."""
import os
import shutil
import sys
import subprocess
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from time import perf_counter
from native_accounts import Client, csrf, form_value
from native_publication import http_bytes

PANEL = "/admin/finance"


def restore(base, pg, env):
    assert pg.data == base / "postgres" and Path(env["NEXUS_STORAGE_DIR"]) == base / "objects"
    query = "SELECT key,kind,order_id,mock_minor,mock_state FROM money.reconciliation ORDER BY key"
    expected = pg.sql(query)
    pg.stop()
    checkpoint = perf_counter()
    backup = base / "cold"
    backup.mkdir()
    def copy(source, destination, name):
        if name == "objects" and os.name == "nt":
            # copytree не переносит DACL. До записи ZIP восстанавливаем
            # защищённый каталог, от которого файлы наследуют доступ.
            (destination / name).mkdir()
            subprocess.run(["icacls", str(destination), "/restore", str(base / "acl.txt")], check=True)
            shutil.copytree(source / name, destination / name, dirs_exist_ok=True)
        else:
            shutil.copytree(source / name, destination / name)

    if os.name == "nt":
        subprocess.run(["icacls", "objects", "/save", "acl.txt"], cwd=base, check=True)
    for name in ("postgres", "objects"):
        copy(base, backup, name)
    started = perf_counter()
    for name in ("postgres", "objects"):
        (base / name).rename(base / ("original-" + name))
        copy(backup, base, name)
    pg.start()
    assert pg.sql(query) == expected
    return started, started - checkpoint


def verify(pg, owner, buyer, guest, free, paid, recovery):
    started, age = recovery
    page = owner.get(PANEL)
    for line in ("операций 6", "Расхождения реестра — 0", "Расхождения остатков — 0",
                 "Ожидают сверки — 0", "2680 коп.", "авторами — 0"):
        assert line in page, line
    for client, version in ((guest, free), (buyer, paid)):
        assert http_bytes(client, "GET", "/files/" + version, 200)[1].startswith(b"PK")
    print(f"PASS cold restore: checkpoint age={age:.3f}s RPO=0 committed operations lost RTO={perf_counter()-started:.3f}s", flush=True)
    buyer.get(PANEL, 404)
    guest.get(PANEL, 303)
    buyer.post(PANEL + "/export", dict(csrf=csrf(buyer, "/cabinet")), 404)
    owner.post(PANEL + "/export", dict(csrf="invalid"), 403)
    _, csv = owner.request("POST", PANEL + "/export", 200, dict(csrf=form_value(page, "csrf")))
    assert csv.splitlines()[0] == "kind,local_minor,mock_minor,matched"
    assert sorted(csv.splitlines()[1:]) == sorted(["sale,100000,100000,true"] * 2 +
        ["refund,30000,30000,true", "refund,70000,70000,true"] + ["transfer,90000,90000,true"] * 2)
    assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='export' AND NOT allowed") == b"1"
    assert pg.sql("SELECT count(*) FROM ops.finance_access WHERE operation='export' AND allowed") == b"1"
    print("PASS owner report, masked export, access audit and free ZIP", flush=True)
    print("DB bytes", pg.sql("SELECT pg_database_size(current_database())").decode(), flush=True)

    def sample(_):
        client = Client(owner.port, owner.cookies)
        begin = perf_counter()
        assert "операций 6" in client.get(PANEL)
        return 1000 * (perf_counter() - begin)

    for workers in (5, 25):
        with ThreadPoolExecutor(workers) as pool:
            list(pool.map(sample, range(workers)))
            start = perf_counter()
            timings = sorted(pool.map(sample, range(100)))
            print(f"owner n=100 workers={workers} p50={timings[49]:.2f} p95={timings[94]:.2f} p99={timings[98]:.2f} ms rps={100/(perf_counter()-start):.1f}", flush=True)


def run_suite(binaries):
    if not __debug__ or os.environ.get("PYTHONOPTIMIZE") or os.environ.get("NEXUS_DATABASE_URL"):
        raise SystemExit("Only disposable finance demo clusters with assertions enabled")
    if not Path(binaries).is_dir():
        raise SystemExit("Pass PostgreSQL bin directory")
    subprocess.run(["cargo", "build", "--locked"], cwd=Path(__file__).resolve().parents[1], check=True)
    cases = {"native_checkout.py": ("PASS automatic order recovery", "PASS Mock checkout", "PASS Mock refunds", "PASS webhook replay"),
             "native_payout.py": ("PASS A+B", "PASS cold restore", "PASS owner report", "PASS destination delay",
                                  "PASS partial dispute hold", "PASS post-transfer decisions")}
    if not cases:
        raise SystemExit("No finance scenarios")
    for name, markers in cases.items():
        result = subprocess.run([sys.executable, str(Path(__file__).with_name(name)), binaries],
                                stdout=subprocess.PIPE)
        sys.stdout.buffer.write(result.stdout)
        sys.stdout.flush()
        result.check_returncode()
        if not markers or any(m.encode() not in result.stdout for m in markers):
            raise SystemExit("Missing finance scenario evidence: " + name)
    print("PASS finance acceptance: order and payout scenarios", flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass PostgreSQL bin directory. External databases and reset are forbidden.")
    run_suite(sys.argv[1])
