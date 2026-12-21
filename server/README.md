# LingKong Relay v1.1.0

桌面中继由 Rust、Tokio 和 Axum 实现。一个进程维护一份设备连接表。中继与桌面应用独立版本化，兼容 v0.16.0 的 v1/v2 客户端，支持 v0.17.0 协商三条 v3 WebSocket。SSH Relay 仍是独立服务。

## v3 实时共享

桌面端先走原有配对与授权，收到第一帧后再协商 v3。中继通过 `/ws/v3/{role}/{lane}` 会合一次性会话，每条连接只匹配同一在线设备、随机通道标识和相反角色。反向代理需保留 WebSocket 升级及 `X-LingKong-Device`、`X-LingKong-Pipe` 头。双方 5 秒内未会合时清理等待记录。

- `video` 发送 LK3F 帧，包含 4 字节大端元数据长度、JSON 元数据和原始 JPEG 字节。接收端最多允许两帧未消费，避免慢网络积压画面。
- `input` 承载人工键鼠、暂停、申请接管与交还。独立的 `mcp` 连接处理 AI 调用。状态变更后原授权及旧帧失效。
- `/health` 保留原 `protocol` 字段，新增 `protocols` 和 `streams`。后者分别显示视频、键鼠和 MCP 活跃通道对数，字节数按相同顺序统计。
- 已同意共享的客户端会验证对方提供的局域网地址。切换直连后，业务连接不再经过云中继，原设备注册连接仍保留。直连中断时回退现有中继，未确认的键鼠动作不自动重发。旧服务器或旧客户端可使用 v2。
- 这套握手仅验证本次会话，不能替代传输加密。不要将配对凭据、通道标识或业务正文写入日志。

## 构建与运行

在完整仓库的根目录使用支持 Rust 2024 的工具链。构建依赖相邻的 `shared/lingkong-protocol`。

~~~sh
cargo build --release --locked --manifest-path server/Cargo.toml
./server/target/release/lingkong-relay
~~~

默认监听 `127.0.0.1:8080`。使用环境变量 `LINGKONG_RELAY_HOST` 和 `LINGKONG_RELAY_PORT` 覆盖监听地址与端口。端口 `0` 让系统分配临时端口，供独立测试使用。使用 `LINGKONG_RELAY_LOG`（`error` / `warn` / `info` / `debug`，默认 `info`）控制结构化日志级别；设置 `LINGKONG_RELAY_LOG_DIR` 后会同时写入按 10 MiB 滚动轮转（最多保留 5 份归档）的 `lingkong-relay.log`，所有日志严格过滤凭据、Token、通道标识、Query 与请求正文。运行时只需目标平台的二进制程序。实际监听配置和服务凭据留在部署机器上。

Linux x86-64 可构建静态 musl 版本。

~~~sh
rustup target add x86_64-unknown-linux-musl
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build --locked --release --manifest-path server/Cargo.toml --target x86_64-unknown-linux-musl
~~~

## 接口和运行方式

| 接口 | 作用 |
| --- | --- |
| `GET /health` | 返回服务名、版本、协议、在线数和当前进程的请求、回包、超时与正文流量计数 |
| `GET /ws/agent` | 设备通过 WebSocket 注册，使用 `device_id` 和 `proto`，兼容可选的 `name` |
| `/relay/{device_id}/{path}` | 转发 HTTP 方法、路径、查询参数、必要请求头和请求正文，以请求 ID 匹配响应 |

- 协议 v1 兼容 JSON 与 Base64。v2 使用大端 4 字节元数据长度、JSON 元数据和可选 zlib 压缩的正文。支持 HTTP gzip 响应。
- 请求等待上限为 45 秒。每台设备最多同时等待 64 个请求。HTTP 请求体与 WebSocket 消息上限各为 32 MiB。重复设备连接以新连接为准。原连接未完成的请求会失败，避免重复执行输入动作。
- 没有数据库。进程重启后设备自动重连，计数清零。在线设备数只统计已注册隧道。远控授权、画面采集与键鼠执行均由客户端处理。
- 中继需要转发认证头及正文。不要记录这些内容。反向代理需要支持 WebSocket 升级和长连接，保持客户端原有地址和路径前缀。
- 运行检查可用 `systemctl status lingkong-relay`、`journalctl -u lingkong-relay` 和 `curl -fsS http://127.0.0.1:8080/health`。如端口已调整，使用实际监听地址。

## Linux 安装与迁移

新装时将二进制放在 `/opt/lingkong-relay/lingkong-relay`，使用 systemd 管理。模板位于 `packaging/lingkong-relay.service.in`。安装前将模板内的运行用户改为本机已有的服务账号，在服务器上设置所需的监听地址和端口。复制到 `/etc/systemd/system/lingkong-relay.service` 后执行 `systemctl daemon-reload` 和 `systemctl enable --now lingkong-relay`。

已有 Python 服务可以使用 `packaging/migrate.sh`。脚本仅适用于名为 `lingkong-relay.service`、工作目录为 `/opt/lingkong-relay`、由单一 ExecStart 启动 server.py、在主 unit 内配置端口的 systemd 服务。迁移前应停下远控操作。Python 进程退出可能需要约一分钟。

1. 先把新二进制放在上述位置，在额外的本地回环端口运行并测试。保留旧进程和 server.py。
2. 核对构建产物 SHA-256。以 root 运行 `bash packaging/migrate.sh apply "$SHA256" "$BIND_IP"`，其中绑定地址必须与原监听范围一致。脚本保留服务账号、端口与重启策略，并建立 5 分钟定时回滚。
3. 检查新版本、两台设备重新上线和各自的 `/api/ping` 转发。若不通过，执行 `bash packaging/migrate.sh rollback`，或等待定时回滚。回滚目录为 `/var/backups/lingkong-relay-1.0.0`。
4. 全部通过后，执行 `bash packaging/migrate.sh confirm` 取消定时回滚。该步骤仍保留旧程序和 unit。只有在确认无需回退时才执行 `bash packaging/migrate.sh cleanup`，此操作会删除旧实现与临时备份。

## 验证

~~~sh
cargo test --locked --manifest-path server/Cargo.toml
cargo test --manifest-path shared/lingkong-protocol/Cargo.toml
python3 server/tests/interop.py --binary server/target/release/lingkong-relay
~~~

互操作测试需要安装 Python 和 aiohttp，仅用作独立测试客户端。它在回环地址上启动临时中继，验证双设备、v3 三通道隔离、协议 v1/v2、压缩、头部转发、并发乱序回包、替换连接和离线清理。也可以用 `--port` 指向一台空闲的临时中继。不要在生产端口运行测试夹具。

Windows Desktop 的首次注册和配置重载测试见仓库根目录 README。可用 `LINGKONG_TEST_RELAY_BIN` 指定本机 Rust 中继可执行文件。

