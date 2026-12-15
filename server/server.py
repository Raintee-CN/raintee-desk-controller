"""
LingKong (灵控) Cloud Relay Server v0.5.0
Ultra-lightweight Binary-Framed HTTP-over-WebSocket reverse tunnel with adaptive zlib/gzip compression.
Authentication headers are forwarded to the desktop client for verification.
The service reads optional LINGKONG_RELAY_HOST and LINGKONG_RELAY_PORT
overrides at startup. Without overrides it listens on the local loopback
interface using aiohttp's default HTTP port.
"""
import asyncio
import base64
import gzip
import json
import logging
import os
import struct
import time
import uuid
import zlib
from dataclasses import dataclass, field
from typing import Dict, Tuple

from aiohttp import WSMsgType, web

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s [%(levelname)s] %(message)s",
)
log = logging.getLogger("lingkong-relay")

MAX_MSG_SIZE = 32 * 1024 * 1024  # 32 MB
REQ_TIMEOUT_SEC = 45.0
COMPRESS_MIN_BYTES = 1024


def encode_binary_frame(meta: dict, raw_body: bytes) -> bytes:
    """Binary Frame v2: [4-byte BE meta_len][UTF-8 JSON meta][raw or zlib-compressed body]."""
    compressed = False
    payload = raw_body
    if len(raw_body) >= COMPRESS_MIN_BYTES:
        z = zlib.compress(raw_body, level=3)
        if len(z) + 64 < len(raw_body):
            payload = z
            compressed = True
    meta = dict(meta)
    meta["compressed"] = compressed
    meta_bytes = json.dumps(meta, separators=(",", ":")).encode("utf-8")
    return struct.pack(">I", len(meta_bytes)) + meta_bytes + payload


def decode_binary_frame(data: bytes) -> Tuple[dict, bytes]:
    if len(data) < 4:
        raise ValueError("Frame too short")
    (meta_len,) = struct.unpack(">I", data[:4])
    if len(data) < 4 + meta_len:
        raise ValueError("Truncated meta")
    meta = json.loads(data[4 : 4 + meta_len].decode("utf-8"))
    payload = data[4 + meta_len :]
    if meta.get("compressed") and payload:
        payload = zlib.decompress(payload)
    return meta, payload


@dataclass
class AgentTunnel:
    device_id: str
    name: str
    ws: web.WebSocketResponse
    proto: int = 1
    connected_at: float = field(default_factory=time.time)
    pending: Dict[str, asyncio.Future] = field(default_factory=dict)


AGENTS: Dict[str, AgentTunnel] = {}


async def handle_health(_request: web.Request) -> web.Response:
    return web.json_response(
        {
            "status": "ok",
            "service": "lingkong-relay",
            "version": "0.5.0",
            "protocol": "binary-v2+zlib",
            "online_devices": len(AGENTS),
        }
    )


async def handle_agent_ws(request: web.Request) -> web.WebSocketResponse:
    device_id = request.query.get("device_id", "").strip()
    name = request.query.get("name", "Unknown-PC").strip()
    proto = int(request.query.get("proto", "1") or "1")
    if not device_id or len(device_id) > 64:
        raise web.HTTPBadRequest(text="Missing or invalid device_id")

    ws = web.WebSocketResponse(heartbeat=45.0, max_msg_size=MAX_MSG_SIZE)
    await ws.prepare(request)

    old = AGENTS.get(device_id)
    if old is not None and not old.ws.closed:
        log.info("Replacing a stale tunnel")
        try:
            await old.ws.close(code=4001, message=b"Replaced by new connection")
        except Exception:
            pass

    tunnel = AgentTunnel(device_id=device_id, name=name, ws=ws, proto=proto)
    AGENTS[device_id] = tunnel
    log.info(
        "Agent ONLINE: proto=v%d (total=%d)",
        proto,
        len(AGENTS),
    )

    try:
        async for msg in ws:
            if msg.type == WSMsgType.BINARY:
                try:
                    meta, body = decode_binary_frame(msg.data)
                except Exception as exc:
                    log.warning("Invalid binary frame: %s", type(exc).__name__)
                    continue
                if meta.get("type") == "http_response":
                    req_id = meta.get("req_id")
                    fut = tunnel.pending.pop(req_id, None)
                    if fut is not None and not fut.done():
                        fut.set_result((meta, body))
            elif msg.type == WSMsgType.TEXT:
                try:
                    data = json.loads(msg.data)
                except Exception:
                    continue
                mtype = data.get("type")
                if mtype == "http_response":
                    req_id = data.get("req_id")
                    fut = tunnel.pending.pop(req_id, None)
                    if fut is not None and not fut.done():
                        b64 = data.get("body_b64", "")
                        body = base64.b64decode(b64) if b64 else b""
                        fut.set_result((data, body))
                elif mtype == "ping":
                    await ws.send_json({"type": "pong", "ts": time.time()})
            elif msg.type == WSMsgType.ERROR:
                log.warning("WS error: %s", type(ws.exception()).__name__)
    finally:
        if AGENTS.get(device_id) is tunnel:
            AGENTS.pop(device_id, None)
        for fut in tunnel.pending.values():
            if not fut.done():
                fut.set_exception(ConnectionError("Agent tunnel disconnected"))
        tunnel.pending.clear()
        log.info("Agent OFFLINE (total=%d)", len(AGENTS))

    return ws


async def handle_relay_http(request: web.Request) -> web.Response:
    device_id = request.match_info.get("device_id", "").strip()
    tail = request.match_info.get("tail", "").lstrip("/")
    tunnel = AGENTS.get(device_id)

    if tunnel is None or tunnel.ws.closed:
        return web.json_response(
            {
                "ok": False,
                "error": f"目标设备 ({device_id}) 当前未连接到公网中继（请确认对方已启动灵控并在线）",
            },
            status=503,
        )

    raw_body = await request.read()
    path = f"/{tail}"
    if request.query_string:
        path = f"{path}?{request.query_string}"

    fwd_headers = {}
    for key in ("Authorization", "Content-Type", "X-LingKong-Caller"):
        val = request.headers.get(key)
        if val:
            fwd_headers[key] = val
    peer_ip = request.remote or "relay"
    if "X-LingKong-Caller" not in fwd_headers:
        fwd_headers["X-LingKong-Caller"] = f"Relay/{peer_ip}"

    req_id = uuid.uuid4().hex
    loop = asyncio.get_running_loop()
    fut = loop.create_future()
    tunnel.pending[req_id] = fut

    req_meta = {
        "type": "http_request",
        "req_id": req_id,
        "method": request.method,
        "path": path,
        "headers": fwd_headers,
    }

    try:
        if tunnel.proto >= 2:
            await tunnel.ws.send_bytes(encode_binary_frame(req_meta, raw_body))
        else:
            req_meta["body_b64"] = (
                base64.b64encode(raw_body).decode("ascii") if raw_body else ""
            )
            await tunnel.ws.send_json(req_meta)
        resp_meta, body_bytes = await asyncio.wait_for(fut, timeout=REQ_TIMEOUT_SEC)
    except asyncio.TimeoutError:
        tunnel.pending.pop(req_id, None)
        return web.json_response(
            {"ok": False, "error": f"中继转发超时 ({REQ_TIMEOUT_SEC}s)，目标设备无响应"},
            status=504,
        )
    except Exception as exc:
        tunnel.pending.pop(req_id, None)
        log.warning("Relay request interrupted: %s", type(exc).__name__)
        return web.json_response(
            {"ok": False, "error": "中继隧道中断"},
            status=502,
        )

    status = int(resp_meta.get("status", 200))
    content_type = resp_meta.get("content_type", "application/json")
    headers = {"Content-Type": content_type}

    # Apply HTTP gzip compression on the external leg if caller accepts gzip
    accept_enc = request.headers.get("Accept-Encoding", "").lower()
    if "gzip" in accept_enc and len(body_bytes) >= COMPRESS_MIN_BYTES:
        gz = gzip.compress(body_bytes, compresslevel=3)
        if len(gz) + 64 < len(body_bytes):
            body_bytes = gz
            headers["Content-Encoding"] = "gzip"
            headers["Vary"] = "Accept-Encoding"

    return web.Response(
        status=status,
        body=body_bytes,
        headers=headers,
    )


def create_app() -> web.Application:
    app = web.Application(client_max_size=MAX_MSG_SIZE)
    app.router.add_get("/health", handle_health)
    app.router.add_get("/ws/agent", handle_agent_ws)
    app.router.add_route("*", "/relay/{device_id}/{tail:.*}", handle_relay_http)
    app.router.add_route("*", "/relay/{device_id}", handle_relay_http)
    return app


def main() -> None:
    host = os.getenv("LINGKONG_RELAY_HOST", "").strip() or "127.0.0.1"
    raw_port = os.getenv("LINGKONG_RELAY_PORT", "").strip()
    if raw_port and not (
        len(raw_port) <= 5 and raw_port.isascii() and raw_port.isdigit() and 1 <= int(raw_port) <= 65535
    ):
        raise SystemExit("LINGKONG_RELAY_PORT must be an integer from 1 to 65535")
    web.run_app(
        create_app(),
        host=host,
        port=int(raw_port) if raw_port else None,
        access_log=None,
    )


if __name__ == "__main__":
    main()
