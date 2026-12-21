"""Independent v0.16 wire fixtures. Use an isolated, empty loopback relay."""
import argparse
import asyncio
import base64
import gzip
import json
import os
import struct
import zlib
from pathlib import Path

import aiohttp


def frame(req_id, data, status=200):
    compressed = len(data) >= 1024
    meta = json.dumps({"type": "http_response", "req_id": req_id,
                       "content_type": "application/octet-stream",
                       "status": status, "compressed": compressed}).encode()
    return struct.pack(">I", len(meta)) + meta + (zlib.compress(data) if compressed else data)


async def request(ws):
    raw = await ws.receive_bytes(timeout=5)
    size, = struct.unpack(">I", raw[:4])
    meta = json.loads(raw[4:4+size])
    assert meta["type"] == "http_request"
    body = raw[4+size:]
    return meta, zlib.decompress(body) if meta.get("compressed") else body


async def check(base):
    async with aiohttp.ClientSession(auto_decompress=False, trust_env=False,
                                     timeout=aiohttp.ClientTimeout(total=10)) as client:
        async def health(n):
            for _ in range(80):
                async with client.get(base + "/health") as r:
                    info = await r.json()
                    assert info["service"] == "lingkong-relay" and info["status"] == "ok"
                    if info["online_devices"] == n:
                        return info
                await asyncio.sleep(.04)
            raise RuntimeError("Unexpected online count")

        async def call(path, data=b"", encoding="identity"):
            async with client.post(base+"/relay/"+path, data=data,
                                   headers={"Authorization":"Bearer fixture",
                                            "X-LingKong-Caller":"fixture",
                                            "Content-Type":"application/json",
                                            "Accept-Encoding":encoding}) as res:
                return res.status, await res.read(), res.headers
        info = await health(0)
        assert (await call("fixture-A/mcp"))[0] == 503
        route = base+"/ws/agent?device_id=fixture-A&proto=2&name=fixture"
        a = await client.ws_connect(route)
        b = await client.ws_connect(base+"/ws/agent?device_id=fixture-B&proto=1")
        await health(2)

        # Legacy JSON and binary tunnels coexist. V2 replies may be out of order.
        legacy = asyncio.create_task(call("fixture-B/mcp", b"hello"))
        old = await b.receive_json(timeout=5)
        assert base64.b64decode(old["body_b64"]) == b"hello"
        await b.send_json({"type": "http_response", "req_id": old["req_id"], "status":201,
                           "body_b64": base64.b64encode(b"ok").decode()})
        assert (await legacy)[:2] == (201, b"ok")
        await b.send_json({"type":"ping"})
        assert (await b.receive_json(timeout=5))["type"] == "pong"

        if 3 in info.get("protocols", []):
            import uuid
            head = {"x-lingkong-device":"fixture-A","x-lingkong-pipe":str(uuid.uuid4())}
            async def connect(role, name):
                return await client.ws_connect(f"{base}/ws/v3/{role}/{name}",headers=head)
            sockets = {}
            for lane in ("video","input","mcp"):
                roles = ("viewer","agent") if lane=="input" else ("agent","viewer")
                sockets[lane] = {k:await connect(k,lane) for k in roles}
            for name, lane in sockets.items():
                await lane["viewer"].send_bytes(name.encode())
                assert await lane["agent"].receive_bytes(timeout=2)==name.encode()
            video = sockets["video"]
            await video["agent"].send_bytes(b"LK3F"+b"x"*500000)
            # Control round trips do not need the viewer to drain video.
            for name in ("input","mcp"):
                await sockets[name]["agent"].send_bytes(b"reply:"+name.encode())
                assert await sockets[name]["viewer"].receive_bytes(timeout=2)==b"reply:"+name.encode()
            assert len(await video["viewer"].receive_bytes(timeout=2))==500004
            counts=(await health(2))["streams"]
            assert [counts[l] for l in sockets]==[1,1,1]
            for lane in sockets.values():
                for socket in lane.values(): await socket.close()
            assert (await health(2))["streams"]["video"]==0
            print("PASS v3 video/input/MCP isolation and close")
        data = b"abc" * 40000
        entry = asyncio.create_task(call("fixture-A/api/share?x=1", data,"gzip"))
        meta, raw = await request(a)
        assert meta["compressed"] and raw == data and meta["path"] == "/api/share?x=1"
        assert meta["method"] == "POST" and meta["headers"]["X-LingKong-Caller"] == "fixture"
        assert meta["headers"]["Authorization"] == "Bearer fixture"
        assert meta["headers"]["Content-Type"] == "application/json"
        await a.send_bytes(frame(meta["req_id"], data, 202))
        status, result, headers = await entry
        assert status == 202 and headers["Content-Type"] == "application/octet-stream"
        assert headers["Content-Encoding"] == "gzip" and gzip.decompress(result) == data

        callers = [asyncio.create_task(call("fixture-A/mcp", bytes([i, 0, 255]))) for i in range(12)]
        packets = [await request(a) for _ in callers]
        for meta, raw in reversed(packets):
            await a.send_bytes(frame(meta["req_id"], raw))
        for i, result in enumerate(await asyncio.gather(*callers)):
            assert result[:2] == (200, bytes([i, 0, 255]))

        pending = asyncio.create_task(call("fixture-A/api/share"))
        await request(a)
        replacement = await client.ws_connect(route)
        assert (await pending)[0] == 502
        await health(2)
        await a.close()
        entry = asyncio.create_task(call("fixture-A/api/ping"))
        meta, _ = await request(replacement)
        await replacement.send_bytes(frame(meta["req_id"], b"ready"))
        assert (await entry)[:2] == (200, b"ready")
        await replacement.close()
        await b.close()
        await health(0)
        print("PASS", info["version"], "v1/v2, two agents, zlib/gzip, 12 out-of-order calls, replacement and cleanup")


async def main(args):
    if args.port:
        return await check("http://127.0.0.1:" + str(args.port))
    proc = await asyncio.create_subprocess_exec(
        str(args.binary.resolve()), stdout=asyncio.subprocess.PIPE,
        env=dict(os.environ, LINGKONG_RELAY_PORT="0", LINGKONG_RELAY_HOST="127.0.0.1"))
    try:
        line = await asyncio.wait_for(proc.stdout.readline(), 10)
        port = int(line.decode().split("ready port=")[-1])
        await check("http://127.0.0.1:" + str(port))
    finally:
        if proc.returncode is None:
            proc.terminate()
        await proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--binary", type=Path)
    group.add_argument("--port", type=int)
    asyncio.run(main(parser.parse_args()))

