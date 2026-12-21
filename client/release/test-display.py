"""Exercise the Web desktop against a synthetic loopback RFB display only.

Usage: python release/test-display.py target/debug/lingkongd.exe
Requires Python Playwright and Edge on Windows or Chromium on Linux.
"""
from contextlib import ExitStack, contextmanager
from pathlib import Path
from queue import Queue
from struct import pack, unpack
from threading import Event, Thread
import os
import socket
import subprocess
import sys
import tempfile

from playwright.sync_api import Error as BrowserError, sync_playwright

HOST = "127.0.0.1"
ORIGIN = "http://127.0.0.1:19829"
WIN = os.name == "nt"
WIDTH, HEIGHT = 64, 48
PIXEL = bytes((38, 147, 212, 255))
FORMAT = pack("!4B3H3B3x", 32, 24, 0, 1, 255, 255, 255, 0, 8, 16)


@contextmanager
def reserve(port):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        if WIN:
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        try:
            sock.bind((HOST, port))
        except OSError:
            raise SystemExit(f"Local port {port} unavailable, test aborted.") from None
        yield sock


class Display:
    """One disposable RFB 3.8 connection, one raw rectangle, no capture API."""
    def __init__(self):
        self.input = Event()
        self.click = Event()
        self.key = Event()
        self.closed = Event()
        self.failed = Event()

    def serve(self, listener):
        try:
            listener.settimeout(25)
            with listener.accept()[0] as sock:
                sock.settimeout(20)
                self.exchange(sock)
        except (OSError, AssertionError):
            self.failed.set()
        finally:
            self.closed.set()

    def exchange(self, sock):
        def read(count):
            data = bytearray()
            while len(data) < count:
                chunk = sock.recv(count - len(data))
                assert chunk, "Truncated RFB message"
                data.extend(chunk)
            return data

        version = b"RFB 003.008\n"
        sock.sendall(version)
        assert read(12) == version
        sock.sendall(b"\x01\x01")  # None, only on the synthetic loopback socket
        assert read(1) == b"\x01"
        sock.sendall(bytes(4))
        read(1)  # ClientInit
        sock.sendall(pack("!HH16sI", WIDTH, HEIGHT, FORMAT, 4) + b"test")
        sent = pressed = down = False
        while kind := sock.recv(1):
            if kind == b"\x00":  # SetPixelFormat
                assert read(19)[3:] == FORMAT
            elif kind == b"\x02":  # SetEncodings
                read(4 * unpack("!xH", read(3))[0])
            elif kind == b"\x03":  # FramebufferUpdateRequest
                read(9)
                if not sent:
                    header = pack("!BxH4Hi", 0, 1, 0, 0, WIDTH, HEIGHT, 0)
                    sock.sendall(header + PIXEL * (WIDTH * HEIGHT))
                    sent = True
            elif kind == b"\x04":  # KeyEvent
                self.input.set()
                held, key = unpack("!B2xI", read(7))
                if key == ord("j"):
                    if down and not held:
                        self.key.set()
                    down = bool(held)
            elif kind == b"\x05":  # PointerEvent
                self.input.set()
                mask, x, y = unpack("!BHH", read(5))
                assert x < WIDTH and y < HEIGHT
                if pressed and not mask:
                    self.click.set()
                pressed = bool(mask & 1)
            else:
                raise AssertionError("Unexpected RFB message")


def stop(process):
    if process.poll() is None:
        process.terminate()
    process.wait(timeout=5)
    process.stdout.close()


def check(stack, binary, home):
    listener = stack.enter_context(reserve(5900))
    with reserve(19829):
        listener.listen(1)
        display = Display()
    process = subprocess.Popen(
        [binary, "--vnc", "--print-pairing-link"], cwd=home,
        env=dict(os.environ, LINGKONG_HOME=str(home / "config"), LINGKONG_MODE="web"),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        creationflags=subprocess.CREATE_NO_WINDOW if WIN else 0,
    )
    stack.callback(stop, process)
    links = Queue()

    def pairing_link():
        for line in process.stdout:
            if line.startswith((ORIGIN + "/#pair=").encode()):
                links.put(line.strip().decode("ascii"))
                return
        links.put(None)

    Thread(target=pairing_link, daemon=True).start()
    url = links.get(timeout=10)
    assert url and process.poll() is None, "Local test daemon did not start"
    Thread(target=display.serve, args=(listener,), daemon=True).start()
    driver = stack.enter_context(sync_playwright())
    browser = driver.chromium.launch(
        channel="msedge" if WIN else None, headless=True,
        args=["--disable-background-networking", "--no-proxy-server",
              "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"],
    )
    stack.callback(browser.close)
    page = browser.new_page(viewport={"width": 1120, "height": 760},
                            reduced_motion="reduce", service_workers="block")
    # The preview only sees a synthetic media stream. A real desktop is
    # never selected or captured in this test.
    page.add_init_script("""Object.defineProperty(navigator.mediaDevices, 'getDisplayMedia', {
      value: async () => {
        const source = document.createElement('canvas');
        source.width = 64; source.height = 48;
        source.getContext('2d').fillRect(0, 0, 64, 48);
        window.testStream = source.captureStream(10);
        window.testSource = source;
        return window.testStream;
      }
    });""")
    page.set_default_timeout(7500)
    page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(ORIGIN + "/") else r.abort())
    errors = []
    page.on("pageerror", lambda _: errors.append("page error"))

    def button(name):
        return page.get_by_role("button", name=name, exact=True)

    stage = "pair"
    try:
        page.goto(url)
        stage = "open desktop"
        button("本机桌面").click()
        button("连接本机桌面").click()
        stage = "render framebuffer"
        canvas = page.locator(".display canvas").first
        canvas.wait_for()
        for _ in range(60):
            if page.evaluate("""([w,h,rgba]) => {
                const c = document.querySelector('.display canvas');
                if (!c || c.width !== w || c.height !== h) return false;
                const p = c.getContext('2d').getImageData(w/2,h/2,1,1).data;
                return rgba.every((value,i) => p[i] === value);
            }""", arg=[WIDTH, HEIGHT, list(PIXEL)]):
                break
            page.wait_for_timeout(50)
        else:
            raise AssertionError("Did not see the synthetic pixel")
        stage = "view-only"
        canvas.click()
        page.keyboard.press("x")
        assert not display.input.wait(0.3), "View-only mode forwarded input"
        stage = "enable input"
        button("允许键鼠").click()
        button("仅查看").wait_for()
        canvas.click()
        page.keyboard.press("j")
        assert display.click.wait(3), "No pointer down/up received"
        assert display.key.wait(3), "No key down/up received"
        stage = "revoke input"
        button("仅查看").click()
        button("允许键鼠").wait_for()
        display.input.clear()
        canvas.click()
        page.keyboard.press("z")
        assert not display.input.wait(0.3), "Input still active after revocation"
        stage = "shortcut and window blur"
        button("允许键鼠").click()
        page.keyboard.press("Shift+Escape")
        button("允许键鼠").wait_for()
        button("允许键鼠").click()
        page.evaluate("window.dispatchEvent(new Event('blur'))")
        button("允许键鼠").wait_for()
        display.input.clear()
        canvas.click()
        page.keyboard.press("a")
        assert not display.input.wait(0.3), "Input after window blur"
        stage = "disconnect"
        button("断开桌面").click()
        button("连接本机桌面").wait_for()
        assert display.closed.wait(3) and not display.failed.is_set(), "RFB did not close cleanly"
        assert not display.input.is_set() and not errors
        stage = "mobile display preview"
        page.set_viewport_size({"width": 360, "height": 690})
        button("选择窗口预览").click()
        button("保存截图").wait_for()
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
        with page.expect_download() as result:
            button("保存截图").click()
        assert result.value.suggested_filename.endswith(".png")
        button("SSH 运维").click()
        assert page.evaluate("window.testStream.getTracks()[0].readyState") == "ended"
        assert not errors
    except BrowserError:
        # Browser navigation exceptions can contain a one-time pairing URL.
        raise SystemExit(f"Display test failed during {stage}.") from None


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions must be enabled.")
    if len(sys.argv) != 2:
        raise SystemExit("Supply the path to the test lingkongd executable.")
    with tempfile.TemporaryDirectory(prefix="lk-display-") as tmp, ExitStack() as stack:
        check(stack, Path(sys.argv[1]).resolve(strict=True), Path(tmp))
    print("Synthetic framebuffer, view-only, pointer, keyboard, revocation and disconnect OK")
