"""Offline smoke tests for the map template and either JSON schema version."""
from pathlib import Path
import json
import sys
import tempfile

from playwright.sync_api import expect, sync_playwright

template = Path(__file__).with_name("navigator.template")
data_path = Path(sys.argv[1]) if len(sys.argv) > 1 else template.parent.parent / "tmp17/map.json"
headless_binary = sys.argv[2] if len(sys.argv) > 2 else "/tmp/chromium"
raw_data = data_path.read_text(encoding="utf-8")
data = json.loads(raw_data)
files = data["files"]
main = data["mainPaths"]
requirements = data["directions"]

with tempfile.TemporaryDirectory(prefix="nexus-navigator-") as directory, sync_playwright() as playwright:
    path = Path(directory) / "navigator.html"
    path.write_text(template.read_text(encoding="utf-8").replace("__DATA__", raw_data.replace("<", "\\u003c")), encoding="utf-8")
    browser = playwright.chromium.launch(executable_path=headless_binary, args=["--no-sandbox", "--disable-dev-shm-usage"])
    for width in (380, 1280):
        page = browser.new_page(viewport={"width": width, "height": 900}, offline=True)
        page_errors = []
        network_requests = []
        page.on("pageerror", lambda error: page_errors.append(str(error)))
        page.on("request", lambda request: network_requests.append(request.url) if request.url.startswith(("http://", "https://")) else None)
        page.goto(path.as_uri())
        listing = page.locator("#results button")
        assert listing.count() == len(files)
        assert page.locator("#results details").count() > 5
        page.locator("#collapse").click()
        assert page.locator("#results details[open]").count() == 0
        page.locator("#expand").click()
        assert page.locator("#results details:not([open])").count() == 0
        page.keyboard.press("/")
        assert page.locator("#query").evaluate("node => document.activeElement === node")
        page.locator("#query").fill("NO_MATCH_CL02AC1")
        assert listing.count() == 0
        page.locator("#query").press("Escape")
        assert listing.count() == len(files)
        first_req = next(key for key, info in requirements.items() if info.get("entries"))
        page.locator("#direction").select_option(first_req)
        assert listing.count() == len(set(requirements[first_req]["entries"]))
        first_ref = requirements[first_req]["entries"][0]
        if first_ref not in files:
            first_ref = next(key for key, info in files.items() if info["path"] == first_ref)
        page.locator(f'#results button[data-key="{first_ref}"]').click()
        assert page.locator("article h2").inner_text() == files[first_ref]["path"]
        link = page.url
        page.goto(link)
        assert page.locator("article h2").inner_text() == files[first_ref]["path"]
        file_paths = {info["path"] for info in files.values()}
        node_with_links = next(
            key for key, info in files.items()
            if any(
                ref in files or ref in file_paths
                for ref in ([edge["to"] for edge in info.get("links", [])] or info.get("related", []))
                if ref != key and ref != info["path"]
            )
        )
        page.goto(path.as_uri() + "#view=target&item=" + node_with_links)
        expect(page.locator("article h2")).to_have_text(files[node_with_links]["path"])
        for edge in files[node_with_links].get("links", []):
            if isinstance(edge.get("condition"), str):
                assert edge["condition"] in page.locator("article").inner_text()
            if isinstance(edge.get("failure"), str):
                assert edge["failure"] in page.locator("article").inner_text()
        assert page.evaluate("window.injected === undefined")
        page.locator("article h3", has_text="Исходящие связи").locator("xpath=following-sibling::ul[1]").get_by_role("button").first.click()
        assert page.locator("article h2").inner_text() != files[node_with_links]["path"]
        reverse_rows = page.locator("article h3", has_text="Входящие связи").locator("xpath=following-sibling::ul[1]")
        assert reverse_rows.get_by_role("button", name=files[node_with_links]["path"], exact=True).count() >= 1
        page.locator("article").get_by_role("button", name="← Назад").click()
        expect(page.locator("article h2")).to_have_text(files[node_with_links]["path"])
        page.locator("#main").click()
        assert listing.count() == len(main)
        page.locator("#diff").click()
        assert listing.count() > 0
        page.locator("#status").select_option("Перенос")
        assert all("Перенос" in row.inner_text() for row in listing.all())
        page.locator("#packages").click()
        assert listing.count() == len(data["packageDependencies"])
        hub = page.locator("#results").get_by_role("button", name="nexus-hub", exact=True)
        hub.focus()
        page.keyboard.press("Home")
        assert page.locator("#results button").first.evaluate("node => document.activeElement === node")
        hub.click()
        assert page.locator("article h2").inner_text() == "nexus-hub"
        package_edges = len(data["packageDependencies"]["nexus-hub"])
        assert page.locator("article h3", has_text="Прямые зависимости").inner_text().endswith(str(package_edges))
        page.locator("#requirements").click()
        assert listing.count() == len(requirements)
        page.locator("#query").fill(first_req)
        assert listing.count() == 1
        listing.first.click()
        assert page.locator("article .tag").inner_text() == first_req
        page.locator("#target").click()
        page.locator("#query").fill("source/module")
        assert page.locator("#results details[open]").count() > 0
        assert page.evaluate("document.documentElement.scrollWidth") <= width
        if "finance" in data:
            page.locator("#finance").click()
            assert listing.count() == len(data["finance"]["steps"]) + 1
            for step in data["finance"]["steps"]:
                listing.filter(has_text=step["name"]).click()
                assert page.locator("#detail h2").inner_text() == step["name"]
                assert page.locator("#detail ol li").count() == len(step["flow"])
                for node in page.locator("#detail > details > summary").all():
                    node.click()
                assert page.evaluate("document.documentElement.scrollWidth") <= width
            page.locator("#query").fill("/integrations/payments/")
            assert listing.count() == 1
            page.locator("#detail ol button").first.click()
            assert page.locator("#detail h2").inner_text() == "source/server/http/payment.rs"
            page.get_by_role("button", name="← Назад").click()
            assert page.locator("#finance").get_attribute("aria-pressed") == "true"
            page.locator("#query").press("Escape")
            listing.last.click()
            assert page.locator("#detail h2").inner_text() == "После первой демонстрации"
        assert page_errors == [], page_errors
        assert network_requests == [], network_requests
        page.screenshot(path=str(template.with_name(f"nav-preview-{width}.png")), full_page=True)
        page.close()
        print(f"Chromium: {width}px, {len(files)} files, {len(main)} main paths, {len(requirements)} requirements, offline interactions OK")
    browser.close()
