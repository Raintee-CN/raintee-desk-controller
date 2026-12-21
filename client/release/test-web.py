"""Loopback-only integration smoke. No user profiles, keys or external hosts."""
from contextlib import ExitStack
from pathlib import Path
import base64
import http.client
import json
import os
import subprocess
import sys
import tempfile
import time

ORIGIN = "http://127.0.0.1:19829"
CLIENT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv[1]).resolve()
WIN = os.name == "nt"
BROWSER = "--browser" in sys.argv
FLAGS = subprocess.CREATE_NO_WINDOW if WIN else 0


def request(path, body=None, token="", web=True, **extra):
    headers = {"Content-Type": "application/json"}
    if web:
        headers["Origin"] = ORIGIN
    if token:
        headers["Authorization"] = "Bearer " + token
    headers.update(extra)
    c = http.client.HTTPConnection("127.0.0.1", 19829, timeout=8)
    try:
        c.request("POST" if body is not None else "GET", path,
                  json.dumps(body).encode() if body is not None else None, headers)
        r = c.getresponse()
        raw = r.read()
        assert r.getheader("Cache-Control") == "no-store"
        return r.status, json.loads(raw) if raw and "json" in r.getheader("Content-Type", "") else None
    finally:
        c.close()


def wait(read, accept):
    for _ in range(120):
        data = read()
        if accept(data):
            return data
        time.sleep(0.05)
    raise AssertionError("state did not converge")


def finish(p):
    if p.stdin:
        p.stdin.close()
    if p.poll() is None:
        p.terminate()
    p.wait(timeout=6)


def verify(stack, root):
    env = dict(os.environ, LINGKONG_MODE="web", LINGKONG_HOME=str(root / "config"))
    if os.environ.get("LINGKONG_TEST_SERVER"):
        cmd = [os.environ["LINGKONG_TEST_SERVER"], "-test.run", "^TestDesktopFixture$"]
    else:
        cmd = ["go", "test", "-mod=readonly", "-run", "^TestDesktopFixture$", "-count=1", "-timeout", "90s", "."]
    server = subprocess.Popen(cmd, env=dict(env, LINGKONG_SSH_FIXTURE=str(root)),
                              cwd=CLIENT / "ssh", creationflags=FLAGS)
    def stop_fixture():
        (root / "done").touch()
        assert server.wait(timeout=10) == 0
    stack.callback(stop_fixture)
    wait(lambda: (root / "fixture.json").exists(), bool)
    profile = json.loads((root / "fixture.json").read_text())
    def exe(name):
        return str(BIN / (name + (".exe" if WIN else "")))
    def child(name, *flags):
        p = subprocess.Popen([exe(name), *flags], env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, cwd=root, creationflags=FLAGS)
        stack.callback(finish, p)
        return p
    d = child("lingkongd", "--print-pairing-link")
    assert d.stdout.readline() and d.poll() is None
    d.stdout.readline()
    url = d.stdout.readline().strip().decode()
    assert url.startswith(ORIGIN + "/#pair=")
    pair = {"code": url.split("=")[-1]}
    key = (root / "config/daemon.token").read_text()
    web = "/api/web/"
    ai = "/api/ssh/ai"
    assert request("/", Host="other.example")[0] == 403
    assert request(web+"pair", pair, Origin="null")[0] == 403
    assert request(web+"pair", pair, web=False)[0] == 403
    assert request(web+"info", {}, key)[0] == 401
    assert request(ai, {"action":"status"}, key)[0] == 403
    assert request(ai, {"action":"run","command":"invalid"}, key, False)[0] == 400
    assert request("/daemon.token")[0] == 404
    assert request(web+"desktop",{"op":"open"},key)[0]==401
    mcp = child("lingkong-mcp")
    def rpc(method, **params):
        mcp.stdin.write((json.dumps(dict(id=1,jsonrpc="2.0",method=method,params=params))+"\n").encode())
        mcp.stdin.flush()
        return json.loads(mcp.stdout.readline())["result"]
    rpc("initialize",protocolVersion="2024-11-05",capabilities={},clientInfo={"name":"test","version":"1"})
    assert [t["name"] for t in rpc("tools/list")["tools"]] == ["lingkong_ssh"]
    def call(accept=True, **args):
        r = rpc("tools/call", name="lingkong_ssh",arguments=args)
        assert bool(r.get("isError")) != accept
        if accept:
            return json.loads(r["content"][0]["text"])
    def status():
        return call(action="status")
    def run(grant, ok=True):
        return call(ok,action="run",grant=grant,task="uptime")
    def phase(p):
        return wait(status,lambda v: v["phase"] == p)
    assert status()["phase"] == "idle"
    assert json.loads(subprocess.check_output([exe("lingkong-cli"),"--json","ssh","status"], env=env))["phase"]=="idle"
    print("Local auth, origin, Host, restricted MCP and CLI OK",flush=True)
    if BROWSER:
        from playwright.sync_api import sync_playwright
        driver = stack.enter_context(sync_playwright())
        browser = driver.chromium.launch(channel="msedge" if WIN else None,headless=True)
        stack.callback(browser.close)
        page = browser.new_page(viewport=dict(width=1240,height=810), reduced_motion="reduce")
        page.set_default_timeout(5500)
        errors=[]
        page.on("pageerror",lambda e: errors.append(type(e).__name__))
        page.on("console",lambda msg: errors.append("CSP") if "violates the following Content Security Policy" in msg.text else None)
        page.goto(url)
        def click(name):
            page.get_by_role("button",name=name, exact=True).first.click()
        click("添加主机")
        assert "#" not in page.url
        token = page.evaluate("sessionStorage.getItem('lingkong.web.session')")
        for text,keyname in [("主机名称","name"),("目标主机","host"),("登录用户","user"),("端口","port"),
                             ("主机指纹","fingerprint"),("主控机私钥文件路径","keyPath")]:
            page.get_by_label(text).first.fill(str(profile[keyname]))
        click("保存主机")
        click("连接 SSH")
        click("连接")
    else:
        token = request(web+"pair",pair)[1]["token"]
        session = None
        def op(name,**args):
            code, out = request(web+"control",dict(op=name, session=session,**args),token)
            assert code == 200, (name,code,out.get("error"))
            return out
        op("protect")
        pid = op("save",profile=profile)["profiles"][0]["id"]
        session = op("connect",id=pid)["session"]
    assert request(web+"pair",pair)[0]==401
    assert request(web+"desktop",{"op":"open"},token)[0]==404
    assert request(ai,{"action":"status"},token,False)[0]==401
    assert not phase("paused").get("grant")
    def grant():
        if BROWSER:
            click("授权 AI 只读")
            click("允许只读查询")
        else:
            op("grant")
        return phase("ai")["grant"]
    old = grant()
    assert run(old)["output"]=="diagnostic complete"
    if BROWSER:
        page.get_by_text("diagnostic complete",exact=False).first.wait_for()
        page.set_viewport_size({"width":390,"height":810})
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
        click("人工接管")
        page.locator(".xterm-helper-textarea").wait_for(state="attached")
        page.locator(".xterm-helper-textarea").focus()
        page.keyboard.type("only-human-input")
        page.locator(".xterm-rows").filter(has_text="only-human-input").wait_for()
        page.keyboard.press("Shift+Escape")
    else:
        op("take",cols=96,rows=24)
        phase("manual")
        op("input",data=base64.b64encode(b"only-human-input").decode())
        wait(lambda:op("status"),lambda v:b"only-human-input" in b"".join(
            base64.b64decode(e["text"]) for e in v["events"] if e["kind"]=="manual"))
    manual = phase("manual")
    assert not manual.get("grant") and "only-human-input" not in str(manual)
    run(old,False)
    if BROWSER:
        click("交还 AI")
        click("结束人工终端并交还")
    else:
        op("grant")
    new = phase("ai")["grant"]
    assert old!=new
    run(old,False)
    assert run(new)["code"]==0
    print("Live SSH output, PTY echo, manual isolation and rotating grant OK",flush=True)
    if BROWSER:
        click("暂停 AI")
        assert not errors, errors
        click("退出")
        click("确认退出")
        page.get_by_text("与本机配对",exact=True).wait_for()
    else:
        op("release")
        phase("paused")
        assert request(web+"logout",{},token)[0]==204
    phase("idle")
    run(new,False)
    assert request(web+"info",{},token)[0]==401
    print("Pause, logout and stale credentials denied OK",flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled.")
    with tempfile.TemporaryDirectory(prefix="lk-web-check-") as tmp, ExitStack() as stack:
        verify(stack, Path(tmp).resolve())
