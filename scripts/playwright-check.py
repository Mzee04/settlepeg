"""Headless check of the SettlePeg dashboard: console errors + proof screenshots for every tab."""
import json, sys
from playwright.sync_api import sync_playwright

URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:4291/"
OUT = "/workspace/settlepeg/docs"
errors, failed = [], []
with sync_playwright() as p:
    b = p.chromium.launch(executable_path="/usr/bin/google-chrome", args=["--no-sandbox"])
    pg = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=1)
    pg.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
    pg.on("pageerror", lambda e: errors.append(f"pageerror: {e}"))
    pg.on("requestfailed", lambda r: failed.append(f"{r.url} {r.failure}"))
    pg.goto(URL, wait_until="networkidle")
    pg.wait_for_selector("[data-testid=phase-rail]")
    pg.wait_for_function("document.querySelector('[data-testid=net-badge]').textContent.includes('slot')", timeout=30000)
    pg.wait_for_timeout(2500)
    info = {
        "net_badge": pg.inner_text("[data-testid=net-badge]"),
        "phase_active": pg.inner_text(".rail li.active b"),
        "book_rows": pg.locator("[data-testid=book] tbody tr").count(),
        "tape_rows": pg.locator("[data-testid=tape] tbody tr").count(),
        "timeline_items": pg.locator("[data-testid=timeline] li").count(),
        "rejected_obs": pg.locator("[data-testid=fixing] tr.rej").count(),
        "official_print": pg.inner_text("[data-testid=fixing] .printbox b"),
        "state_badge": pg.locator(".badges .badge").nth(2).inner_text(),
    }
    pg.screenshot(path=f"{OUT}/dashboard-proof.png", full_page=True)
    pg.locator("[data-testid=fixing]").screenshot(path=f"{OUT}/dashboard-fixing-integrity.png")

    pg.click("[data-testid=tab-abort]")
    pg.wait_for_selector("text=Why it aborted")
    info["abort_timeline"] = pg.locator("[data-testid=timeline] li").count()
    pg.screenshot(path=f"{OUT}/dashboard-abort.png", full_page=True)

    pg.click("[data-testid=tab-pyth]")
    pg.wait_for_selector("[data-testid=pyth]")
    info["pyth_print"] = pg.inner_text("[data-testid=pyth] .printbox b")
    pg.screenshot(path=f"{OUT}/dashboard-pyth.png", full_page=True)

    pg.click("[data-testid=tab-live]")
    pg.wait_for_selector("[data-testid=terminal]")
    pg.wait_for_function("document.querySelector('[data-testid=terminal]').textContent.includes('Phase')", timeout=30000)
    pg.wait_for_timeout(2500)
    info["live_text"] = pg.locator("[data-testid=terminal] .kv").first.inner_text()[:300]
    info["live_book_rows"] = pg.locator("[data-testid=terminal] tbody tr").count()
    pg.screenshot(path=f"{OUT}/dashboard-live-terminal.png", full_page=True)

    pg.click("[data-testid=tab-sim]")
    pg.wait_for_selector("[data-testid=simulator]")
    pg.click("text=Place TAS order")
    pg.click("[data-testid=spike]")
    pg.click("[data-testid=publish]")
    pg.wait_for_timeout(300)
    info["sim_msg"] = pg.inner_text("[data-testid=sim-msg]")
    info["sim_tape_first"] = pg.locator("[data-testid=simulator] .wide tbody tr").first.inner_text()
    pg.screenshot(path=f"{OUT}/dashboard-simulator.png", full_page=True)
    b.close()
info["console_errors"] = errors
info["failed_requests"] = failed
print(json.dumps(info, indent=2))
sys.exit(1 if errors else 0)
