"""Desktop navigation regression tests with isolated IPC and synthetic responses."""
import argparse
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright


DIST = Path(__file__).resolve().parents[1] / "dist"
ORIGIN = "https://desktop.test"
PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
SNAP = dict(active=False, mode="idle", hud_full=False, hud_keys=False, exclude_hud_from_capture=True,
            glow_intensity=0.88, cursor_x=0, cursor_y=0, action_count=0, status_text="本机待命",
            human_yield_enabled=True, flight_recorder_enabled=True, privacy_shield_enabled=True)


def run(browser, screens):
    page = browser.new_page(viewport={"width": 1140, "height": 780})
    page.set_default_timeout(4500)
    errors, calls, patches = [], [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    snapshot = SNAP.copy()
    state = dict(phase="watching", frame=0, transport="relay", offerLan=True, cloudPair=True, lanMs=3)
    host = dict(ok=True, device_id="LK-000-000", device_name="测试设备", temp_pin="------",
                relay_enabled=True, relay_connected=True, relay_url="https://relay.example.com",
                relay_setup_pending=False, remote_access_enabled=False, remote_read_only=False)
    devices = [{"id": "desktop-01", "name": "办公电脑"}]

    interrupted = False
    native_hidden = False
    widths = []
    focus, view_actions = [], []

    def serve(route):
        request = route.request
        url = urlsplit(request.url)
        path = url.path
        if url.netloc != "desktop.test":
            errors.append("Unexpected network request outside the fixture")
            return route.abort()
        if path == "/":
            return route.fulfill(path=DIST / "index.html")
        if path.startswith("/assets/"):
            return route.fulfill(path=DIST / "assets" / Path(path).name)
        data = request.post_data_json if request.post_data else {}
        result = {"ok": True}
        if path == "/api/health":
            result["snapshot"] = snapshot
        elif path == "/api/remote/info":
            result = host
        elif path == "/api/devices":
            result["roster"] = dict(active_device_id="local", devices=devices)
            if data.get("action") == "ping":
                result["latency_ms"] = 16
        elif path == "/api/config":
            if data.get("human_yield_enabled") is False:
                return route.fulfill(status=500, json={"ok":False,"error":"测试配置无法写入"})
            if "trusted_controller" in data:
                host["trusted_controller_id"] = data["trusted_controller"].split(".")[0] or None
            patches.append(data)
            snapshot.update(data)
            host.update({key: val for key, val in data.items() if key in host})
            result["snapshot"] = snapshot
        elif path == "/api/ai-focus":
            result["targets"] = focus
        elif path == "/api/monitors":
            result["monitors"] = []
        elif path == "/api/frame":
            result.update(base64_data=PIXEL, mime_type="image/png")
        elif path == "/api/view":
            action = data["action"]
            view_actions.append(action)
            state["phase"] = {"take": "manual", "resume": "watching", "pause": "paused",
                              "release": "paused", "stop": "ended"}.get(action, state["phase"])
            if action in ("relay","lan"):
                state.update(transport=action,offerLan=False)
            if action == "frame":
                import time
                time.sleep(.03)
                widths.append(data["width"])
                if native_hidden:
                    return route.fulfill(json=dict(ok=True, hidden=True))
                if interrupted:
                    return route.fulfill(json=dict(ok=True,transport="v2",recovering=True))
            state["frame"] += 1
            result.update(**state, readOnly=False, monitor=0, monitors=1, revision=1, image=PIXEL)
        elif path == "/api/call":
            name, action = data["name"], data["arguments"].get("action")
            calls.append(name)
            if name == "cua_flight_log":
                result["data"] = dict(
                    sessions=[dict(session_id="session-a", updated_at="2026-01-01 08:00:00", event_count=2, frame_count=1)],
                    events=[dict(seq=1, timestamp="08:00:00", kind="keyboard_type", payload=dict(char_len=8)),
                            dict(seq=2, timestamp="08:00:01", kind="screenshot", frame_path="fixture", payload=dict(image_size=[800,600]))])
            elif name == "cua_privacy_shield":
                result["data"] = {"rules": [{"id": "item", "pattern": "测试规则"}]}
            elif name == "cua_window_manage":
                result["data"] = {"windows": [{"title": "示例窗口", "process_name": "fixture", "pid": 1}]}
            elif name == "cua_screenshot":
                result.update(image_base64=PIXEL, image_mime="image/png")
            elif name == "cua_session_control":
                snapshot.update(active=action != "stop", mode={"pause":"yielded", "resume":"controlling", "stop":"idle"}[action])
            else:
                errors.append("Unexpected tool request")
        else:
            errors.append("Unexpected endpoint " + path)
            return route.fulfill(status=404)
        route.fulfill(json=result)

    page.route("**/*", serve)
    page.add_init_script("""
      window.__TAURI_INTERNALS__ = {
        transformCallback: () => 1, unregisterCallback: () => {},
        invoke: async (cmd, args) => {
          if (cmd === "get_daemon_auth") return {base_url: location.origin, token: "fixture"};
          if (cmd === "update_status") return {phase: "idle", managed: false};
          if (cmd === "ssh_control") return {phase:"idle", profiles:[], events:[], cursor:0, session:null};
          return 1;
        }
      };
    """)

    def shot(name):
        assert page.evaluate("""() => document.documentElement.scrollWidth <= innerWidth &&
            [...document.querySelectorAll('main,main aside,header.bar,.preview')].every(
              el => el.scrollWidth <= el.clientWidth+2)"""), name
        if screens:
            screens.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(screens / ("desktop-" + name + ".png")))

    def button(name):
        return page.get_by_role("button", name=name, exact=True)

    def click(name):
        button(name).click()

    page.goto(ORIGIN)
    expect(button("观屏")).to_be_visible()
    assert not calls and "演练" not in page.locator("body").inner_text()
    shot("home")
    click("输入识别码")
    expect(page.get_by_label("对方识别码")).to_be_focused()
    expect(button("测速")).not_to_be_visible()
    click("更多操作 办公电脑")
    click("测速")
    expect(page.get_by_text("在线 16ms",exact=True)).to_be_visible()
    click("更多操作 办公电脑")
    click("本机截图")
    expect(button("重新截图")).to_be_visible()
    click("清除")
    page.set_viewport_size({"width":960,"height":640})
    shot("compact")
    click("操作记录")
    expect(page.get_by_text("键盘输入 · 8 个字符")).to_be_visible()
    expect(page.get_by_text("char_len",exact=False)).not_to_be_visible()
    shot("history")
    page.get_by_text("事件详情",exact=True).first.click()
    expect(page.get_by_text("char_len",exact=False)).to_be_visible()
    click("查看截图")
    expect(page.get_by_role("dialog")).to_be_visible()
    page.keyboard.press("Escape")
    click("系统设置")
    expect(page.get_by_placeholder("填写可信中继地址")).to_have_value("https://relay.example.com")
    assert "cua_window_manage" not in calls and "cua_privacy_shield" not in calls
    shot("settings")
    field = page.get_by_placeholder("填写可信中继地址")
    field.fill("http://test.example")
    field.press("Tab")
    assert not patches
    expect(button("保存中继设置")).to_be_disabled()
    page.get_by_label("我了解 HTTP",exact=False).check()
    click("保存中继设置")
    expect(page.get_by_text("中继设置已保存。")).to_be_visible()
    assert patches == [{"relay_url":"http://test.example","relay_enabled":True}]
    click("安全与隐私")
    expect(page.get_by_text("测试规则")).to_be_visible()
    pause = page.get_by_label("大幅移动鼠标时自动暂停 AI")
    pause.click()
    expect(page.get_by_role("alert")).to_contain_text("测试配置无法写入")
    expect(pause).to_be_checked()
    click("关闭")
    assert "cua_window_manage" not in calls
    page.get_by_text("高级选项 · 从可见窗口添加").click()
    expect(page.get_by_text("示例窗口",exact=False)).to_be_visible()
    click("显示与预览")
    expect(button("简洁模式")).to_have_attribute("aria-pressed","true")
    click("完整模式")
    expect(page.get_by_role("slider")).to_be_visible()
    page.get_by_label("显示组合键数量和输入字符数").check()
    expect(page.get_by_label("显示组合键数量和输入字符数")).to_be_enabled()
    assert patches[-1] == {"hud_keys": True}
    shot("display")
    page.get_by_text("高级调试 · 本机截图").click()
    page.get_by_label("截图标注").select_option("som")
    assert not page.get_by_text("点击下方 UIAutomation").count()
    click("AI 接入")
    expect(button("复制 JSON")).to_be_visible()
    click("应用更新")
    click("查看更新")
    expect(page.get_by_role("dialog")).to_be_visible()
    page.keyboard.press("Escape")
    click("SSH 运维")
    expect(button("添加主机")).to_be_visible()
    shot("ssh")
    click("桌面远控")
    page.locator("details.trust summary").click()
    trust = page.get_by_label("主控信任码")
    trust.fill("LK-222-333."+"A"*43)
    expect(trust).to_be_focused()
    page.set_viewport_size({"width":390,"height":750})
    expect(button("信任主控")).to_be_enabled()
    assert page.locator("details.trust").evaluate("e => e.scrollWidth <= e.clientWidth + 1")
    click("信任主控")
    expect(button("撤销免确认")).to_be_visible()
    assert patches[-1]["trusted_controller"].startswith("LK-222-333.")
    shot("trusted-controller")
    click("撤销免确认")
    expect(trust).to_be_visible()
    assert patches[-1]["trusted_controller"] == ""
    page.locator("details.trust summary").click()
    page.set_viewport_size({"width":1030,"height":740})
    # Background follow only attaches to a live session. A hidden window
    # must never initiate a new share, nor stop MCP when the preview closes.
    page.evaluate("""() => {
        window.mockHidden = true;
        Object.defineProperty(document,'hidden',{get:()=>window.mockHidden,configurable:true});
    }""")
    focus.append(dict(source="mcp-123",seq=1,device="desktop-01",monitor=0,action="cua_screenshot"))
    page.wait_for_timeout(2050)
    assert not view_actions
    page.evaluate("()=>{window.mockHidden=false;document.dispatchEvent(new Event('visibilitychange'))}")
    expect(button("申请接管")).to_be_enabled()
    assert view_actions[0] == "attach" and "open" not in view_actions
    native_hidden = True
    page.wait_for_timeout(320)
    assert "detach" in view_actions
    native_hidden = False
    page.evaluate("()=>window.dispatchEvent(new Event('focus'))")
    expect(button("申请接管")).to_be_enabled()
    assert view_actions.count("attach") >= 2 and "open" not in view_actions
    page.evaluate("()=>{window.mockHidden=true;document.dispatchEvent(new Event('visibilitychange'))}")
    page.wait_for_timeout(200)
    assert "detach" in view_actions and "stop" not in view_actions
    focus.clear()
    page.wait_for_timeout(2000)
    page.evaluate("()=>{delete document.hidden;document.dispatchEvent(new Event('visibilitychange'))}")
    click("观屏")
    expect(button("申请接管")).to_be_enabled()
    expect(button("切换直连")).to_be_visible()
    button("继续中继").focus()
    page.keyboard.press("Tab")
    expect(button("切换直连")).to_be_focused()
    shot("remote")
    page.set_viewport_size({"width":530,"height":755})
    expect(button("切换直连")).to_be_visible()
    assert page.locator(".route-offer").evaluate("(e) => e.scrollWidth <= e.clientWidth + 1")
    shot("lan-offer")
    page.set_viewport_size({"width":1030,"height":740})
    click("切换直连")
    expect(page.get_by_text("局域网直连 · v3")).to_be_visible()
    click("切回中继")
    expect(button("切换直连")).not_to_be_visible()
    expect(page.get_by_text("中继 · v3")).to_be_visible()
    interrupted = True
    expect(page.get_by_text("网络波动，正在恢复画面…",exact=True)).to_be_visible()
    expect(button("申请接管")).to_be_disabled()
    interrupted = False
    expect(button("申请接管")).to_be_enabled()
    assert 640 in widths
    state["trusted"] = True
    expect(button("直接接管")).to_be_enabled()
    click("直接接管")
    expect(button("系统设置")).to_be_disabled()
    expect(button("交还 AI")).to_be_enabled()
    click("交还 AI")
    click("确认交还")
    expect(button("系统设置")).to_be_enabled()
    click("停止共享")
    click("本机预览")
    assert "stop" in view_actions
    page.set_viewport_size({"width":390,"height":750})
    shot("narrow")
    page.set_viewport_size({"width":960,"height":640})
    snapshot.update(active=True,mode="controlling",hud_full=False,hud_keys=False)
    page.reload()
    click("暂停本机")
    click("恢复本机")
    click("停止本机接管")
    expect(button("停止本机接管")).not_to_be_visible()
    snapshot.update(active=True,mode="controlling")
    page.goto(ORIGIN + "/?view=overlay")
    expect(page.get_by_text("灵控接管中")).to_be_visible()
    expect(page.locator("canvas")).to_have_count(0)
    snapshot.update(hud_full=True)
    page.reload()
    expect(page.locator("canvas")).to_have_count(1)
    page.emulate_media(reduced_motion="reduce")
    expect(page.locator("canvas")).to_have_count(0)
    expect(page.get_by_text("灵控接管中")).to_be_visible()
    # Exercise the real Svelte notice using an isolated in-memory Tauri bridge.
    page.add_init_script("""
        window.sample = {phase:'pending', decision:'test', name:'LK-000-000',code:'12AB34',
            readOnly:false, localPause:false, activity:'测试'};
        window.__TAURI_INTERNALS__ = { invoke: async (cmd, args) => {
            if (cmd === 'share_notice') return structuredClone(window.sample);
            if (cmd !== 'share_decide') throw Error('unexpected IPC');
            window.choice = args.action;
            window.sample.phase = args.action === 'pause' ? 'paused' :
                window.sample.phase === 'requesting' ? 'manual' : 'watching';
            window.sample.localPause = args.action === 'pause';
            window.sample.decision += '-next';
        }};
    """)
    def fits(w, h):
        page.set_viewport_size({"width": w, "height": h})
        page.wait_for_timeout(80)
        assert page.evaluate("""() => {
            const doc=document.documentElement;
            return doc.scrollHeight <= innerHeight && doc.scrollWidth <= innerWidth &&
                Array.from(document.querySelectorAll('button')).every(b =>
                    b.getBoundingClientRect().bottom <= innerHeight && b.getBoundingClientRect().right <= innerWidth);
        }"""), (w, h, page.locator("main").inner_text())
    page.set_viewport_size({"width":312,"height":102})
    page.goto(ORIGIN + "/?view=share")
    expect(button("允许 AI 控制")).to_be_visible()
    button("拒绝").focus()
    page.keyboard.press("Tab")
    expect(button("仅允许观屏")).to_be_focused()
    fits(312,102)
    shot("notice")
    fits(280,102)
    click("允许 AI 控制")
    expect(button("暂停控制")).to_be_visible()
    fits(312,48)
    shot("notice-active")
    click("暂停控制")
    expect(button("恢复 AI")).to_be_visible()
    fits(280,48)
    click("恢复 AI")
    expect(button("暂停控制")).to_be_visible()
    page.evaluate("() => Object.assign(window.sample,{phase:'requesting',decision:'next'})")
    expect(button("允许手动接管")).to_be_visible()
    fits(312,102)
    shot("notice-take")
    click("允许手动接管")
    expect(page.get_by_text("手动控制中")).to_be_visible()
    fits(312,48)
    page.evaluate("() => Object.assign(window.sample,{phase:'watching',readOnly:true,decision:'view'})")
    expect(page.get_by_text("仅观屏",exact=True)).to_be_visible()
    expect(button("暂停控制")).to_have_count(0)
    fits(312,48)
    shot("notice-view")
    assert not errors, errors
    page.close()
    print("PASS workspaces, lazy reads, settings, timeline, desktop handback, local controls, reduced motion")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    with sync_playwright() as pw:
        edge = pw.chromium.launch(channel="msedge", headless=True)
        try:
            run(edge, args.screenshots)
        finally:
            edge.close()
