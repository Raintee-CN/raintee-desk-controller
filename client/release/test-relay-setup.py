"""Exercise the built Desktop UI with isolated IPC and daemon responses.

Run after pnpm build with Python Playwright and Edge installed.
"""
import argparse
import asyncio
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

DIST = Path(__file__).resolve().parents[1] / "dist"
ORIGIN = "https://desktop.test"
FRESH = dict(ok=True, device_name="测试设备", device_id="LK-000-000", temp_pin="------",
             relay_setup_pending=True, relay_enabled=False, relay_url="", relay_connected=False)


def run(browser, screenshots):
    page = browser.new_page(viewport={"width": 1140, "height": 780}, reduced_motion="reduce")
    page.set_default_timeout(5000)
    errors, calls = [], []
    host = FRESH.copy()
    page.on("pageerror", lambda err: errors.append(str(err)))

    def submit(request):
        calls.append(request)
        if request["action"] == "skip":
            host.update(relay_setup_pending=False)
            return
        if "bad.example" in request["url"]:
            return "请检查中继地址"
        host.update(relay_setup_pending=False, relay_enabled=True, relay_url=request["url"])

    def route(req):
        url = urlsplit(req.request.url)
        if url.netloc != "desktop.test":
            errors.append("Unexpected network request outside the fixture")
            req.abort()
        elif url.path.startswith("/api/"):
            reply = {
                "/api/remote/info": host,
                "/api/devices": {"ok": True, "roster": {"active_device_id": "local", "devices": []}},
                "/api/ai-focus": {"targets": []},
            }.get(url.path, {"ok": True})
            req.fulfill(json=reply)
        elif url.path == "/":
            req.fulfill(path=DIST / "index.html")
        elif url.path.startswith("/assets/"):
            req.fulfill(path=DIST / "assets" / Path(url.path).name)
        else:
            req.fulfill(status=404, body="")

    page.route("**/*", route)
    page.expose_function("mockSetup", submit)
    page.add_init_script("""
      window.__TAURI_INTERNALS__ = {
        transformCallback: () => 1, unregisterCallback: () => {},
        invoke: async (cmd, args) => {
          if (cmd === "get_daemon_auth") return {base_url: location.origin, token: "fixture"};
          if (cmd === "update_status") return {phase: "idle", managed: false};
          if (cmd === "relay_setup") {
            const error = await window.mockSetup(args.request);
            if (error) throw error;
            return null;
          }
          return 1;
        }
      };
    """)
    dialog = page.locator("dialog[open]")
    address = dialog.locator("#relay-base")
    connect = dialog.get_by_role("button", name="验证并连接")
    reopen = page.get_by_role("button", name="配置中继", exact=True)

    def check_layout(name):
        assert dialog.evaluate("""d => d.scrollWidth <= d.clientWidth && d.clientHeight <= innerHeight &&
            d.getBoundingClientRect().left >= 0 && d.getBoundingClientRect().right <= innerWidth &&
            getComputedStyle(d).animationName === 'none'""")
        if screenshots:
            screenshots.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(screenshots / (name + ".png")))

    page.goto(ORIGIN)
    expect(address).to_be_focused()
    expect(connect).to_be_disabled()
    assert not calls
    check_layout("relay-first")
    page.keyboard.press("Tab")
    expect(dialog.get_by_role("button", name="暂不设置")).to_be_focused()
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    expect(reopen).to_be_focused()
    assert calls == [{"action": "skip"}] and not host["relay_enabled"]
    page.reload()
    expect(reopen).to_be_visible()
    expect(dialog).to_have_count(0)
    reopen.click()
    page.set_viewport_size({"width": 360, "height": 610})
    address.fill("http://relay.example")
    ack = dialog.get_by_role("checkbox")
    expect(connect).to_be_disabled()
    ack.check()
    expect(connect).to_be_enabled()
    address.fill("http://relay.example/other")
    expect(ack).not_to_be_checked()
    check_layout("relay-http")
    address.fill("https://bad.example")
    expect(ack).to_have_count(0)
    address.press("Enter")
    expect(dialog.get_by_role("alert")).to_be_visible()
    expect(address).to_be_focused()
    assert not host["relay_enabled"] and not calls[-1]["allowHttp"]
    address.fill("http://relay.example")
    ack.check()
    connect.click()
    expect(dialog.get_by_text("正在连接中继", exact=True)).to_be_visible()
    assert calls[-1] == {"action": "connect", "url": "http://relay.example", "allowHttp": True}
    host.update(relay_connected=True)
    expect(dialog.get_by_text("本机已上线", exact=True)).to_be_visible()
    done = dialog.get_by_role("button", name="完成")
    expect(done).to_be_focused()
    done.click()
    page.set_viewport_size({"width": 960, "height": 640})
    page.reload()
    expect(page.get_by_text("中继在线", exact=True)).to_be_visible()
    expect(dialog).to_have_count(0)
    expect(reopen).to_have_count(0)

    # A failed or stale read must not trigger setup for configured devices.
    host.update(relay_connected=False, relay_enabled=False, relay_setup_pending=True)
    page.reload()
    expect(page.get_by_text("测试设备", exact=False).first).to_be_visible()
    expect(dialog).to_have_count(0)
    host.update(ok=False)
    page.reload()
    expect(page.get_by_text("本机设备", exact=True)).to_be_visible()
    expect(dialog).to_have_count(0)
    expect(reopen).to_have_count(0)

    host.update(FRESH)
    page.reload()
    expect(address).to_be_focused()
    address.fill("https://relay.example")
    connect.click()
    expect(dialog.get_by_text("设置已保存，尚未上线", exact=True)).to_be_visible(timeout=13000)
    check_layout("relay-offline")
    dialog.get_by_role("button", name="查看中继设置").click()
    advanced = page.get_by_placeholder("填写可信中继地址")
    expect(advanced).to_be_focused()
    expect(advanced).to_have_value("https://relay.example")
    assert len(calls) == 4 and not errors, errors
    print("PASS fresh, skip/reload, reopen, keyboard, HTTP consent, retry, online, legacy, offline, layout")


async def check_registration():
    folder = DIST.parents[1] / "server"
    binary = os.environ.get("LINGKONG_TEST_RELAY_BIN")
    if not binary:
        build = await asyncio.create_subprocess_exec("cargo", "build", "--locked", cwd=folder)
        if await build.wait():
            raise RuntimeError("Rust relay build failed")
        target = Path(os.environ.get("CARGO_TARGET_DIR", folder / "target"))
        binary = target / "debug" / ("lingkong-relay.exe" if os.name == "nt" else "lingkong-relay")
    relay = await asyncio.create_subprocess_exec(
        binary, env=dict(os.environ, LINGKONG_RELAY_HOST="127.0.0.1", LINGKONG_RELAY_PORT="0"),
        stdout=asyncio.subprocess.PIPE)
    try:
        line = await asyncio.wait_for(relay.stdout.readline(), 10)
        port = int(line.decode().strip().split("ready port=")[-1])
        with tempfile.TemporaryDirectory(prefix="lingkong-relay-") as profile:
            Path(profile, "relay-fixture").touch()
            env = dict(os.environ, LOCALAPPDATA=profile, COMPUTERNAME="fixture",
                       LINGKONG_TEST_PROFILE=profile, LINGKONG_TEST_RELAY_PORT=str(port))
            test = "server::relay_setup::tests::first_run_and_restart_register_on_local_relay"
            proc = await asyncio.create_subprocess_exec(
                "cargo", "test", "--locked", "-p", "lingkong", "--bin", "lingkong", test,
                "--", "--ignored", "--exact", cwd=DIST.parent, env=env, stdout=asyncio.subprocess.PIPE)
            stdout, _ = await proc.communicate()
            print(stdout.decode(errors="replace"))
            if proc.returncode or b"1 passed" not in stdout:
                raise RuntimeError("Desktop registration test failed")
    finally:
        if relay.returncode is None:
            relay.terminate()
        await relay.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument("--with-relay", action="store_true", help="Also run the Rust client against the Rust relay on loopback")
    args = parser.parse_args()
    if args.with_relay:
        asyncio.run(check_registration())
    with sync_playwright() as pw:
        edge = pw.chromium.launch(channel="msedge", headless=True)
        try:
            run(edge, args.screenshots)
        finally:
            edge.close()
