"""Validate the Release Architecture package with Python 3.11+."""
from pathlib import Path
import collections
import csv
import graphlib
import json
import re
import sys

root=Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).parent
manifest=root/"NEXUS-HUB-Release-Registry-1.0.json"
d=json.loads(manifest.read_text(encoding="utf-8"))
f=d["files"]
tbl=d["dataDictionary"]
paths={v["path"]:key for key,v in f.items()}
assert len(paths)==len(f)==d["counts"]["target"]
assert len(set(d["mainPaths"]))==d["counts"]["main"]
assert len(d["retireAfterReview"])==d["counts"]["retire"]
assert set(d["retireAfterReview"]) <= set(d["mainPaths"])
assert len(d["directions"])==40 and len(d["areas"])==20
assert {x for x,v in f.items() if v["delivery"]=="future"}=={k for k,v in f.items() if v["stage"]==6}
for p in paths:
    assert not p.startswith("/") and ".." not in p.split("/") and "..." not in p and " " not in p,p
assert len({p.casefold() for p in paths})==len(paths),"Potential path collision on Windows"
assert all(not any("/".join(p.split("/")[:n]) in paths for n in range(1,len(p.split("/")))) for p in paths),"File is used as directory"
assert set(d["retireAfterReview"]).isdisjoint(paths)
assert all(set(v["entries"])<=set(f) and v["entries"] for v in d["directions"].values())
reverse=collections.defaultdict(set)
edges=set()
for k,v in f.items():
    assert set(v["tables"]) <= set(tbl),(k,v["tables"])
    for item in v["links"]:
        dest=item["to"]
        assert k!=dest and dest in f,(k,item)
        edge=(k,dest,item["kind"],item["action"])
        assert edge not in edges,edge
        edges.add(edge)
        reverse[dest].add(k)
        assert not(v["delivery"]=="1.0" and f[dest]["delivery"]=="future") or item["kind"]=="future",edge
    assert {x["to"] for x in v["links"]}==set(v["related"])
assert len(edges)==d["counts"]["links"]
assert all(set(v["incoming"])==reverse[k] for k,v in f.items())

packages=list(graphlib.TopologicalSorter(d["packageDependencies"]).static_order())
assert len(packages)==7
assert set(d["packageDependencies"]["nexus-hub"])==set(packages)-{"nexus-hub"}
assert all(set(d["packageDependencies"][p])=={"nexus-foundation"} for p in packages if p not in {"nexus-hub","nexus-foundation"})
assert d["packageDependencies"]["nexus-foundation"]==[]

assert len(tbl)==d["counts"]["tables"]
matches=0
for name,t in tbl.items():
    assert t["schema"] in paths and t["writeOwner"] in paths,name
    assert name in f[paths[t["schema"]]]["tables"],name
    assert t["columns"] and t["keys"] and t["retention"],name
    cols={c.split()[0].strip("`") for c in t["columns"]}
    for key in t["keys"]:
        for target in re.findall(r"(?:references|→|->)\s*`?([a-z_]+\.[a-z_]+)",key,re.I):
            assert target in tbl,(name,key,target)
            assert tbl[target]["schema"]==t["schema"]==d["schema"],(name,key,target)
            matches+=1
assert d["schema"] == "source/database/schema.sql"
assert {p for p in paths if p.endswith(".sql")} == {d["schema"]}
assert all(t["schema"] == d["schema"] for t in tbl.values())
project = root.resolve().parents[1]
if (project/"source/Cargo.toml").exists():
    assert (project/d["schema"]).is_file()
    assert {p.name for p in (project/"source/database").rglob("*.sql")} == {"schema.sql"}
    assert not (project/"source/database/migrations").exists()
if (root/"TREE.txt").exists():
    assert (root/"TREE.txt").read_text(encoding="utf-8").splitlines() == [
        "\t".join((k, v["delivery"], v["path"])) for k,v in sorted(f.items(),key=lambda row:row[1]["path"])
    ]
all_apis={}
for row in d["routes"]:
    assert row["file"] in paths
    if row["view"]:
        assert row["view"] in paths
    assert row["check"] in paths
    for op in row["operationPolicies"]:
        endpoint=re.sub(r"\{[^}]+\}","{}",op["route"])
        assert endpoint not in all_apis,endpoint
        all_apis[endpoint]=op
        if endpoint.startswith("POST /admin/"):
            assert op["permission"] not in {"public","account.self","admin.view","wiki.edit","contest.participate","dispute.participant"},op
        if "/integrations/" in endpoint and endpoint.startswith("POST"):
            assert op["permission"].startswith("integration."),op
assert len(all_apis)==d["counts"]["endpoints"]
for field in ("linux","windows"):
    tracked={p for p in d["releaseManifest"][field] if p.startswith(("config/","doc/")) or p.startswith("startup")}
    assert all(p in paths or "source/"+p in paths for p in tracked)
if (root/"FILES.csv").is_file():
    with (root/"FILES.csv").open(encoding="utf-8-sig",newline="") as stream:
        assert {(r["id"],r["path"]) for r in csv.DictReader(stream)}==set((k,v["path"]) for k,v in f.items())
if (root/"LINKS.csv").is_file():
    with (root/"LINKS.csv").open(encoding="utf-8-sig",newline="") as stream:
        assert {(r["from"],r["to"],r["kind"],r["symbol_or_action"]) for r in csv.DictReader(stream)}==edges
page=(root/"NEXUS-HUB-Release-Map-1.0.html").read_text(encoding="utf-8")
m=re.search(r'<script[^>]+type="application/json"[^>]*>(.*?)</script>',page,re.S)
assert m and json.loads(m[1])==d,"Offline navigator and schema diverged"
finance = d["finance"]
assert len(finance["steps"]) == len({s["issue"] for s in finance["steps"]}) == 6
assert set(finance["existing"] + finance["later"]) <= set(f)
for s in finance["steps"]:
    assert s["flow"] and s["failure"] and s["result"]
    assert set(s["flow"] + s["related"]) <= set(f), s["issue"]
routes_md = (root / "ROUTES.md").read_text(encoding="utf-8")
for method in ("GET", "HEAD"):
    for path in ("/resources/{id}/download", "/files/{id}"):
        operation = method + " " + path
        assert any(p["route"] == operation and p["permission"] == "file.read"
                   for r in d["routes"] if r["direction"] == "P08" for p in r["operationPolicies"])
        assert "| " + operation + " |" in routes_md
for row in d["routes"]:
    if row["direction"] != "P09":
        continue
    for op in row["operationPolicies"]:
        target = "F132" if op["route"].startswith("POST /integrations/") else "F249"
        assert row["file"] == f[target]["path"]
        assert any("| " + op["route"] + " |" in line and row["file"] in line for line in routes_md.splitlines())
assert set(d["directions"]["P09"]["entries"]) >= {"F132","F249","F072","F037","F030"}
print(f"OK: {len(f)} paths, {len(edges)} edges, {len(packages)} acyclic crates, {len(tbl)} tables, {matches} FK target references, {len(all_apis)} route patterns")

