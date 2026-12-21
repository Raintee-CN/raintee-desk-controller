# LingKong 灵控

**通过 MCP 操作 Windows 桌面，在 SSH 工作台监督 AI 查询并随时接管。**

LingKong 是一款面向 AI 助手的桌面远控程序。它通过模型上下文协议（MCP）提供截图、窗口管理和键鼠操作等工具。AI 助手可以在本机执行任务，也可以通过可信主控或逐次授权操作远程电脑。你可以在主控端观看实时画面、接管键鼠，完成后再交还给 AI。

**作者** Raintee　·　**平台** Windows、Linux、Termux　·　**许可证** [MIT](LICENSE)

**[下载 Windows x64 安装版](https://github.com/Raintee-CN/raintee-desk-controller/releases/latest)**　·　[查看当前源码的更新说明](client/release/notes.md)

## Windows 工作台 · v0.17.4

| 工作区 | 常用操作 |
| --- | --- |
| 桌面远控 | 连接设备、跟随 AI、观看实时画面、手动接管和交还。点设备旁的「更多操作」可测速或移除配对。 |
| SSH 运维 | 管理主机、查看 AI 的只读查询、接管终端。切换工作区后，顶部仍可看到活动连接并随时断开。 |
| 操作记录 | 按需读取本机会话。选择会话查看最近 250 条事件摘要，展开详情或打开历史截图。 |
| 系统设置 | 配置桌面中继、局域网连接、AI 接入、安全与隐私、显示与预览、应用更新。 |

默认的简洁模式会在接管期间显示静态边框、状态条和紧急停止提示。需要指针轨迹、点击波纹和拖拽连线时，在「系统设置 → 显示与预览」选择完整模式。键盘提示默认关闭，开启后只显示输入字符数或组合键数量。系统开启减少动态效果时，接管提示使用静态显示。

「本机截图」按需获取一帧画面。可在「显示与预览 → 高级调试」为本次工作台的手动截图选择坐标网格、控件编号或光标准星。MCP 仍可独立指定截图参数。自 v0.16.0 起，工作台、托盘、CLI 和本机接口均已移除演练功能，相关自动化需移除 `lingkong-cli demo` 或 `/api/demo` 调用。

## Web 控制台

在运行灵控的设备上用浏览器配对。SSH 连接、私钥签名和 AI 授权由独立的 `lingkongd` 管理，网页已内置，无需另装桌面应用或运行前端开发服务器。

| 能力 | Windows Desktop | Windows、Linux、Termux 的 Web 控制台 |
| --- | --- | --- |
| SSH 主机、实时 AI 查询、人工终端、接管和交还 | 支持 | 支持，窄屏提供虚拟方向键、Esc、Tab 和 Ctrl+C |
| MCP 工具 | Windows 桌面工具与 SSH | 仅 `lingkong_ssh`，AI 看不到人工终端和桌面 |
| 画面和键鼠 | Windows 原生桌面和已授权远程设备 | Linux 可用浏览器选窗预览。可选接入本机已有 VNC 桌面，支持人工键鼠和保存截图 |
| 更新 | Windows 安装版支持签名自动更新 | 便携包手动替换四个程序，数据独立保留 |

### 启动

1. 选择适合当前系统和架构的 Web 便携包，核对同名 `.sha256`。Linux x64 构建可用于 Ubuntu 24.04 等提供 glibc 2.39 或更高版本的系统。较旧系统可按下文在本机编译。Termux 使用 `termux-arm64` 包，在 Termux 的 `$HOME` 内解压，避免直接从 Android 共享存储执行。
2. 在解压目录运行 `./lingkongd`，Windows PowerShell 使用 `.\lingkongd.exe`。保持终端运行，复制终端中的一次性链接到**同一设备**的浏览器，或在 `http://127.0.0.1:19829/` 粘贴配对码。请勿转发、截图或记录配对链接。首次配对成功后可在当前标签页刷新。
3. 添加主机，核对 SSH 主机指纹后连接。在网页上按需允许 AI 只读查询。进入人工终端后输入由你独占，交还时重新授权。切到后台会暂停 AI，回到前台后需主动恢复。Android 可能挂起后台进程，操作期间请保持 Termux 服务运行。
4. 在控制台点击「退出」会断开 SSH 并生成新的配对链接。关闭标签页后如需再次配对，在原终端输入 `reset` 并回车可立即断开旧会话。按 `Ctrl+C` 停止服务。

可在 Linux 或 Termux 中执行以下命令。假定已将压缩包和校验文件放到当前目录，按实际下载的版本替换第一行文件名，Linux x64 请把平台改为 `linux-x64`。

~~~sh
pkg=lingkong-web-v0.16.0-termux-arm64.tar.gz
sha256sum -c "$pkg.sha256" &&
  mkdir -p "$HOME/lingkong" &&
  tar -xzf "$pkg" -C "$HOME/lingkong" &&
  cd "$HOME/lingkong" &&
  ./lingkongd
~~~

### 连接 Codex 与 CLI

在另一个终端进入解压目录。为 Web 模式使用独立名称，已配置的 Windows Desktop 可继续使用。MCP 客户端与服务需要在同一设备、同一用户下运行。

~~~sh
./lingkong-cli web status
./lingkong-cli ssh status
codex mcp add lingkong-web --env LINGKONG_MODE=web -- "$PWD/lingkong-mcp"
~~~

~~~powershell
$env:LINGKONG_MODE = "web"
.\lingkong-cli.exe web status
.\lingkong-cli.exe ssh status
codex mcp add lingkong-web --env LINGKONG_MODE=web -- "$PWD\lingkong-mcp.exe"
~~~

在助手中重新加载工具，然后要求「用 lingkong-web 确认 SSH 授权状态，已授权时查询运行时间」。Web 模式仅接受预设的四项查询。Linux 和 Termux 默认使用 Web 模式。Windows 同时运行两个版本时优先选择 Desktop，可用 `LINGKONG_MODE=web` 或 `desktop` 固定目标。

### 本机桌面

- **Linux 窗口预览**　在「本机桌面」点击「选择窗口预览」，从浏览器的共享选择器选择窗口或屏幕。仅在本标签页绘制画面，点击「保存截图」才会生成本机 PNG。需要支持屏幕共享的浏览器和图形会话。
- **本机 VNC 桌面**　若已运行仅监听 `127.0.0.1:5900` 且启用认证的 VNC 服务，以 `./lingkongd --vnc` 启动，再点击「本机桌面 → 连接本机桌面」。通过 [noVNC](https://github.com/novnc/noVNC/tree/v1.7.0) 显示画面。初始仅查看，点击「允许键鼠」开启人工输入，按 `Shift+Esc` 或让窗口失焦可释放。切到后台、返回 SSH、退出或停止服务都会断开 VNC。灵控不随包提供 VNC 服务。Termux 可连接自身的虚拟桌面，无法通过此入口控制 Android 系统界面。
- Windows 设备间的屏幕共享、远程 AI 键鼠和接管仍使用 Desktop。Web 模式不会向 MCP 提供 VNC、浏览器预览或人工输入。

### 数据与会话

服务只绑定 `127.0.0.1:19829`。配对码 10 分钟有效，仅可用一次。浏览器凭据保存在当前标签页的会话存储中。服务检测到 30 秒无工作台心跳会暂停 AI，120 秒无心跳会断开 SSH，30 分钟后登录凭据失效。MCP 和 CLI 独立使用启动时生成的本机 `daemon.token`。请勿将端口映射到局域网或公网。

Web 配置目录在 Linux 和 Termux 上默认为 `$XDG_CONFIG_HOME/lingkong`，未设置时为 `$HOME/.config/lingkong`。Windows 使用 `%LOCALAPPDATA%\LingKong\Web`。可在启动服务及 MCP、CLI 前统一设置 `LINGKONG_HOME` 为本机专用绝对目录。Unix 目录仅限当前用户访问，权限为 `700`，连接列表与本机凭据权限为 `600`。SSH 主机信息保存在 `ssh-profiles.json` 中，包含路径和指纹。私钥保留在主控机，口令和中继令牌仅在本次连接中使用。便携版升级前退出工作台和 MCP、停止服务，核对新包后同时替换四个程序。

## SSH 运维与人工接管

在 Desktop 或 Web 控制台管理主机、登录和授权。每个工作台同一时间只打开一个 SSH 会话。目标需提供 SSH 服务并已允许当前账号使用公钥登录。人工交互还需目标支持终端，预设 AI 查询面向 Linux。

1. 在主控机打开 **SSH 运维 → 添加主机**，填写名称、目标主机、端口、登录用户和主控机私钥文件的绝对路径。请从可信管理员或目标主机控制台独立核对 SSH 主机公钥的 `SHA256:…` 指纹。多种主机密钥并存时优先使用 Ed25519，其次是 ECDSA 和 RSA SHA-2。主机指纹与用户登录公钥指纹不同。
2. 选择直接连接，或选择 **SSH 中继** 并填写已有 ssh-relay 的中继地址、节点 ID 和可选的本机 CA 文件路径。中继需提供匹配名称的可信 TLS 证书，节点需预先允许该 SSH 目标。仅使用 ssh-relay 的 TCP 转发通道，主控机向目标验证主机指纹并完成 SSH 认证。原桌面中继配置独立，直接连接时无需中继。
3. 保存后点 **连接 SSH**。如需私钥口令或中继客户端令牌，在本机弹窗中输入。连接后默认暂停 AI。点 **授权 AI 只读** 并核对主机和可执行的查询。此授权适用于本机接入灵控的 MCP 和 CLI 客户端。请使用权限受限的 SSH 账号。
4. 可以对 Codex 说「通过灵控 SSH 查看当前已授权主机的内存和根分区空间」。工作台显示每次查询的命令、输出和退出码，可停止本次查询、暂停 AI 或断开连接。连续 10 分钟无查询会自动暂停。
5. 点 **人工接管** 会立即撤销旧授权并停止正在进行的查询，随后打开独立的交互式终端。按 `Shift + Esc` 可把焦点移回工具栏。输入和终端输出不返回给 AI。交还前先保存工作，点 **交还 AI** 并确认，人工终端关闭后才会发放新授权。远端后台任务可能继续运行。AI 需重新查询状态，无法继承人工终端的目录或环境。

**Windows Desktop 的连接与隐私。** `%LOCALAPPDATA%\LingKong\ssh-profiles.json` 单独保存主机、用户名、路径与指纹。一台主机的私钥仅由主控机辅助程序读取，用于本地签名。私钥内容、口令、中继令牌和终端历史不写入连接列表。请勿在配置名称或命令中包含秘密。AI 只读查询的结果会发送给调用它的助手，请按需授权。关闭主窗口或从托盘停止接管会断开 SSH。SSH 工作台与灵控本机桌面自动化互斥，断开连接并离开工作台后可恢复桌面操作和安装更新。

**Windows 安装版接入 Codex。** 已使用安装版的用户可以沿用现有 MCP 路径，更新后重新加载工具列表。首次添加可在 PowerShell 执行以下命令。

~~~powershell
codex mcp add lingkong -- "$env:LOCALAPPDATA\LingKong Desktop\lingkong-mcp.exe"
codex mcp get lingkong
~~~

`lingkong_ssh` 先用 `{"action":"status"}` 确认当前目标。只有 `phase` 为 `ai` 时会返回本轮授权标识 `grant`，再用 `{"action":"run","task":"uptime","grant":"<本轮授权标识>"}` 查询。可选任务为 `uptime`、`memory`、`disk`、`load`。命令固定，工具不接收任意命令、登录信息、目标地址或人工终端输入。每次只执行一项，最长等待 25 秒，输出上限 64 KiB。CLI 提供 `ssh status` 和 `ssh run <任务> --grant <本轮授权标识>`。切换或暂停后，请先等待重新授权。

## 安装与自动更新

从 v0.8.0 起，Desktop、MCP 和 CLI 由同一个 Windows 安装包管理。首次安装需要手动运行安装包。建议在主控机和被控机上分别安装。

1. 在系统托盘中退出旧版灵控，关闭正在运行的 CLI 和 AI 助手的灵控 MCP 进程。
2. 从 [GitHub Releases](https://github.com/Raintee-CN/raintee-desk-controller/releases/latest) 下载并运行文件名以 `windows-x64-setup.exe` 结尾的安装包。首次安装可用 `Get-FileHash` 与同一版本的 `SHA256SUMS.txt` 比对。自动更新使用 Tauri 签名，当前安装包没有 Windows Authenticode 证书签名。
3. 打开新版。程序独立安装，继续使用原有设置、设备列表和隐私规则。从便携版迁移时，在「系统设置 → AI 接入」中重新复制 MCP 配置，更新助手中的路径。如果给 CLI 设置过路径，也要改到新目录。之后的就地升级无需再改路径。

**点击工作台顶栏的版本号或「系统设置 → 应用更新」可查看更新。** 安装版启动后自动检查一次，随后每 6 小时复查。发现正式版后会在后台下载。弹窗显示更新说明、速度和进度，允许取消或稍后安装。也可以手动检查并选择下载。便携版和源码构建仅支持检查与查看下载地址。

桌面端从 GitHub Releases 的 `latest.json` 读取版本信息，用内置公钥校验安装包和签名中的版本号。验签失败会丢弃下载，无法连接更新源时可继续使用原版本。仅在用户确认后安装。观屏、接管、等待授权或使用 SSH 工作区时会暂时禁止安装。

安装前先保存工作、结束会话和 CLI 任务。更新会重启桌面端，空闲的 MCP 进程会退出。更新完成后重新启动 AI 助手。如果有文件一直被占用，安装器将中止，关闭占用程序后重试。

### 恢复上一版

从安装版升级时，安装器会备份上一版的程序及 WebView2 加载库。从 v0.8.0 升级时会加入 SSH 辅助程序，回退到 v0.8.0 会移除该程序，连接列表仍保留。写入失败时会尝试自动恢复。首次安装没有上一版备份。新版本若无法正常启动，在退出所有灵控进程后，从安装目录打开 PowerShell 并运行以下脚本。

~~~powershell
.\Restore-Previous.ps1
~~~

脚本只恢复程序文件和安装标记，保留设备、配置和操作记录。Windows 的「已安装的应用」列表可能仍显示安装器登记的版本，请以打开后工作台显示的版本为准。

## AI 如何操作桌面

接入支持 MCP 的 AI 助手后，你可以直接用自然语言描述任务。

> 请找到本机已打开的记事本。如果当前文档是空白的，就输入“本周计划”并截图给我确认，先不要保存。如果已有内容，就停下来。

AI 助手可以先查询窗口列表，定位记事本，再通过截图确认当前文档。灵控可以在截图上为按钮、输入框等控件标注编号，AI 据此选择控件、输入文字，再次截图检查结果。

任务由 AI 助手规划，灵控负责执行工具调用。屏幕边框和状态条会告诉你 AI 正在观察、操作，还是已暂停。

## 接入 AI 助手

**本机使用无需启动中继服务。** 首次运行时，灵控默认以本机为操作目标。

1. 安装并打开 LingKong Desktop。
2. 打开「系统设置 → AI 接入」，在「MCP 客户端配置」中点击「复制 JSON」。
3. 将 `lingkong` 配置合并到 AI 助手的 MCP 设置中，重新加载工具列表。该配置通过标准输入输出（stdio）启动 `lingkong-mcp.exe`。
4. 首次连接时，可以让 AI 只列出本机当前可见的窗口，确认它能够读取桌面状态。

## 连接两台电脑

实时观屏和人工接管要求两端至少使用 v0.7.0。建议两端使用同一正式版。旧版远程调用缺少本次共享授权，无法直接控制新版被控端。

### 首次启动配置中继

v0.14.0 起，Windows Desktop 在没有本机配置文件时会显示「设置桌面中继」。后台启动时，打开主窗口后再设置。已有配置的设备升级后保留原有选择。

1. 在两台设备填写相同的可信中继地址。已有设备可在「系统设置 → 中继与连接」查看地址。推荐 HTTPS，使用 HTTP 需要确认明文传输风险。
2. 点击「验证并连接」。灵控先访问中继的 `/health` 接口，验证通过后保存地址并开启「启动时连接中继」。验证失败时可修改地址重试。
3. 等待「本机已上线」。若显示「设置已保存，尚未上线」，请检查网络及反向代理是否支持 WebSocket。灵控会继续重试，可在「桌面远控」查看状态。

只需本机功能时选择「暂不设置」，以后可在「桌面远控」点击「配置中继」。引导不会开启局域网共享或信任其他设备。

### 配对设备

在「系统设置 → 中继与连接」中选择连接方式。

- **局域网直连**　被控端开启局域网申请，复制本机配对串，通过安全渠道发给主控端。主控端打开「桌面远控 → 使用局域网配对串」，粘贴并导入。配对串包含长期密钥，直连使用 HTTP，只适合可信、隔离的网络。
- **中继连接**　两端填写同一个可信的 [中继服务](server/) 地址。被控端开启「启动时连接中继」并点「保存中继设置」，主控端输入对方的识别码和临时验证码，点击「立即连接」。建议使用 HTTPS 和 WSS。中继能读取转发内容，当前协议没有端到端加密。项目不内置中继地址。

### 通过 MCP 在后台操作

两台 Windows 电脑都安装 v0.17.4 或更高版本后，在被控端指定一次可信主控，步骤见下节。已信任的设备升级后沿用原配置。

1. 把主控机的 `lingkong-mcp.exe` 接入 AI 助手。给助手提供目标设备的识别码和当前验证码，让它调用 `cua_device_manage` 的 `connect` 操作。已有有效配对时可以直接使用已有设备。
2. 调用 `cua_screenshot` 查看目标，再按需点击或输入。主控程序未运行时，MCP 会在托盘启动它。后台按需获取截图，不持续推送预览视频，也不会把主窗口切到前台。
3. 需要观察时打开主控工作台，启用「跟随 AI」或点击目标设备的「观屏」。最小化或收起主窗口会停止预览。AI 发起的后台会话在没有预览和调用时保留 60 秒，空闲断开后可按需重连。未打开观屏时，助手可调用 `cua_session_control` 的 `stop` 主动释放后台会话。
4. 点击「暂停 AI」或接管时，AI 会停止操作。操作结束后交还，助手须先重新截图。被控端始终提供共享状态条和停止入口。主动停止后台共享后，新的后台请求不会自动恢复控制，可通过桌面端重新申请并由被控端允许。

未建立信任时，后台请求会返回原因，不会自动弹出共享申请。仍可使用桌面端申请单次授权。配对验证码变化后需要重新连接。请勿把验证码写入公开配置或仓库。

### 免确认连接

v0.17.1 支持在被控端指定一台可信主控。主控机进入「桌面远控 → 本机设备 → 免确认连接」复制本机信任码，在被控机同一位置粘贴并选择「信任主控」。信任码包含主控识别码与公钥。请通过自己可核实的渠道传递。主控私钥只保存在该主控的应用数据目录。

主控使用有效识别码和验证码配对后，客户端会签名验证本次连接。在工作台观屏时，验证通过即显示实时画面，AI 可按已有权限操作，点「直接接管」即可切换为人工控制。被控端仍显示共享状态条，可暂停、停止或开启「仅观屏」。选择「撤销免确认」会结束当前共享。信任只对这个方向生效，不会改变 SSH 或全局局域网权限。临时验证码在被控端重启或刷新后仍需更新。设备签名不会加密中继流量。

手动观屏时，未设置可信主控、签名不匹配或使用旧版会发起共享申请。双方核对窗口显示的核对码，由被控端选择「允许 AI 控制」「仅允许观屏」或「拒绝」。仅观屏模式只向主控端展示画面，不开放 AI 工具和人工输入。被控端默认在右上角显示小型授权窗，共享开始后缩为状态条。可拖动标题栏，也可最小化到任务栏并随时还原。最小化不会同意请求或停止共享。新的接管申请会重新展开窗口，关闭窗口会结束共享。

## 观看 AI 操作与手动接管

从 v0.17.0 起，客户端配合 Relay v1.1.0 会在共享开始、显示首帧后启用 v3。实时画面、手动键鼠和 MCP 分别使用独立连接。旧版被控端使用兼容模式。帧率随硬件和网络变化。网络变慢时自动下调画面分辨率，丢弃过期帧，等待新画面后再恢复输入。连续超时会结束共享。

**本次共享的线路选择**　通过识别码连接的设备也会探测对方提供的局域网地址。验证成功后，观屏区可选「切换直连」或「继续中继」。选直连后可切回中继。不会修改设备配对地址或打开全局局域网远控。中继仍用于设备上线及故障回退。

**AI 选择线路**　用 `cua_device_manage(action="route",route="status")` 查询当前共享的线路和探测延迟。AI 可传入 `lan`、`relay` 或 `auto`。自动策略优先使用经过验证的可用直连。人工已选「继续中继」时，AI 不得覆盖。本次会话没有局域网路径时继续走中继。若动作回执丢失，请先检查画面，不要自动重发。

### 操作步骤

1. **观看**　想看实时画面时打开主控工作台。默认跟随当前 MCP 会话实际操作的设备与显示器，单次调用的 `device` 优先。运行多个助手时，可在画面上方选择会话。左侧显示实时画面、光标、操作类型、帧率和取帧往返时间。橙框标出 AI 最近一次局部截图的范围。
2. **固定画面**　在设备列表点击「观屏」或关闭「跟随 AI」。只固定画面不会修改 AI 的默认目标。「设为 AI 目标」会修改 AI 和 CLI 的默认目标。一个主控窗口同时只保持一个共享会话，切换设备时旧会话结束，新设备按自身设置验证。
3. **接管**　可信主控点击「直接接管」即可暂停 AI 并获得控制权。其他主控点击「申请接管」，由被控端点击「允许手动接管」。也可先点「暂停 AI」停下来检查画面。点击、双击、右键、滚动和拖动只对有效画面生效。拖动在松手后一次发送。点进远程输入框后，可用画面下方的文本框发送中文，或用下拉菜单发送编辑快捷键。
4. **释放或交还**　按一次 `Esc` 或点击「释放控制」，AI 会保持暂停。需要继续时点击「恢复 AI」并确认。也可以在操作完成后直接点击「交还 AI」并确认。AI 必须先重新截图才能继续操作。交还恢复工具权限，外部助手若已结束任务，需要在助手里重新发起任务。
5. **结束**　任何一方都可点击「停止共享」。关闭或最小化主控工作台只会结束 AI 后台会话的预览，手动发起的普通观屏会话会断开。重新连接时会重新验证配对凭据和主控签名。切回本机操作请在设备列表选择「切回本机」。

### 权限与隐私

- 被控端用户可随时暂停控制或停止共享。由被控端暂停后，只能在被控端恢复。被控端的紧急快捷键为 `Ctrl + Alt + Esc`，接管期间也可以快速连按两次 `Esc`。
- 主控窗口失焦会释放人工控制。被控端拒绝超过 1.8 秒的旧帧输入，普通观屏断联超过 6 秒终止会话，后台 MCP 会话空闲 60 秒后终止。恢复网络后不会重放积压按键。
- 远程画面会遮挡灵控自己的窗口和隐私规则命中的区域。若画面大面积被遮挡，请让被控端用户将主工作台最小化，保留共享提示窗。请在输入敏感信息前停止共享。
- 实时预览使用独立的 JPEG 帧，不改写 AI 的截图坐标和控件编号。网络较慢时自动降低预览分辨率。共享预览、远程 AI 截图和远程输入正文不写入灵控操作记录。外部 AI 助手可能按自身设置保留工具返回的截图。
- 远程 AI 仅能列出未受保护的窗口，无法直接管理窗口、修改本机隐私配置或读取操作记录。下表中的完整能力适用于本机。

## MCP 工具

`lingkong-mcp.exe` 与 v0.17.4 Desktop 配套时提供 10 个工具。旧版 Desktop 不会显示 SSH 工具。除设备管理和 SSH 外，其他工具可以通过 `device` 指定目标设备。省略时使用当前目标，传入 `local` 表示本机。

| 工具 | 用途 |
| --- | --- |
| `lingkong_ssh` | 查询本机 SSH 授权状态，执行已授权的只读系统查询 |
| `cua_device_manage` | 列出、连接、切换或移除设备，检查连通性 |
| `cua_session_control` | 开始、暂停、恢复或结束会话，查询当前状态 |
| `cua_screenshot` | 截取显示器画面或局部区域，可叠加坐标网格或控件编号 |
| `cua_click_element` | 按截图中的控件编号点击按钮或输入框 |
| `cua_mouse_action` | 移动鼠标、点击、拖拽或滚动 |
| `cua_keyboard_action` | 输入文本、按键或发送组合快捷键 |
| `cua_window_manage` | 列出、激活、最小化、最大化或还原窗口 |
| `cua_privacy_shield` | 查看和管理隐私打码规则 |
| `cua_flight_log` | 查询历史会话及操作记录 |

## Rust 桌面中继

LingKong Relay v1.1.0 使用 Rust、Tokio 和 Axum，兼容 v0.16.0 桌面客户端和既有 v1、v2 隧道。服务端与桌面端共用 [二进制编解码库](shared/lingkong-protocol/)，编译时请保留仓库的相对目录。设备在线表和等待中的请求只保存在内存中。

在仓库根目录运行 `cargo run --locked --release --manifest-path server/Cargo.toml`。默认监听 `127.0.0.1:8080`。可用 `GET /health` 检查版本、协议和在线数。独立部署、升级回滚和兼容性测试见 [中继服务说明](server/README.md)。

## 从源码运行客户端

### Web 便携包

需要支持 Edition 2024 的 Rust 工具链、对应平台的链接器、Go 1.26 或更高版本、Node.js、pnpm 和 Python 3.10 或更高版本。以下命令仅构建可移植的组件。使用 Termux 时可直接选择已交叉编译的 Android ARM64 包。

~~~sh
cd client
pnpm install --frozen-lockfile
python3 release/build-web.py
~~~

Windows 可使用 `python` 代替 `python3`。脚本会构建并内嵌 Web 页面，在 `target/portable/v0.16.0/` 生成压缩包和 SHA256 校验文件。需要手动构建时，先执行 `pnpm run build:web`，再执行 `cargo build --release --locked -p lingkong-daemon -p lingkong-mcp -p lingkong-cli` 并将同平台的 `lingkong-ssh` 辅助程序放在同一目录。使用 `python3 release/test-web.py target/release` 验证本机临时 SSH 服务、MCP、CLI 和授权切换。安装 Python Playwright 和对应浏览器后，可追加 `--browser` 测试 Web 界面，或用 `python3 release/test-display.py target/release/lingkongd` 测试模拟桌面。Windows 上使用 Edge 并为程序路径添加 `.exe`。测试不访问真实桌面、私钥或用户配置。

### Windows Desktop

构建环境需要支持 Edition 2024 的 Rust 工具链、对应的链接器、WebView2、Go 1.26 或更高版本、Node.js 和 pnpm。在 Windows 上从项目根目录打开 PowerShell，运行以下命令。

```powershell
Set-Location .\client
pnpm install --frozen-lockfile
pnpm run build
cargo build --workspace --exclude lingkong-daemon --locked
go -C ssh build -mod=readonly -trimpath -buildvcs=false -o ..\target\debug\lingkong-ssh.exe .
.\target\debug\lingkong.exe
```

构建完成后，桌面客户端、MCP、命令行工具和 SSH 辅助程序会一起生成在 `client/target/debug/` 中。在 `client/` 下运行 `.\target\debug\lingkong-cli.exe --help` 可查看命令行用法。

### 验证

在客户端目录运行以下命令。自动化测试使用模拟手势和合成画面。

~~~powershell
cargo test --workspace --locked
go -C ssh test -mod=readonly ./...
cargo test -p lingkong-session --locked tests::desktop_live_helper -- --exact --ignored
node --experimental-strip-types --test src/lib/components/remoteInput.test.mjs src/lib/webApi.test.mjs
~~~

在 Windows 上构建桌面前端并安装 Python Playwright 和 Edge 后，执行 `python release/test-workbench.py` 可用模拟接口检查导航、按需读取、接管交还、设置、历史截图和减少动态效果。可追加 `--screenshots target/workbench-check` 保存测试画面。

首次启动引导测试需要先运行 `pnpm run build`，并安装 Edge 和 Python Playwright。执行 `python release/test-relay-setup.py --with-relay`，在临时配置目录下测试 Rust 中继注册和配置重载，再用模拟接口检查引导界面。省略 `--with-relay` 可单独测试界面。

SSH 联调测试依赖上一步生成的调试版辅助程序，使用临时密钥和本机回环模拟服务，覆盖查询、接管、中断、人工输入、重新授权和过期授权拒绝。无需真实服务器或个人私钥。

验证免确认连接时，检查已登记的主控是否直接出现画面，接管后 AI 是否暂停，撤销免确认后是否恢复弹窗。逐次授权模式的双机验收可先打开一个空白记事本。确认拒绝共享后没有画面，仅观屏时不能输入。重新授权后让 AI 输入一行测试文字，在主控端接管并添加一行，再交还 AI。检查 AI 能读取新内容，且未重复之前的操作。最后断开连接，确认双方均停止共享。

## 构建签名发行版

维护者使用 Windows x64 GNU 工具链、PowerShell 7.2 或更高版本，以及支持 `signer sign --app-version` 的 Tauri CLI 2。发行版由 [构建脚本](client/release/build.ps1) 统一打包。签名时仅在本机使用 Windows 当前用户加密保存的密钥，工作区仅包含公钥。编译普通开发版不需要签名密钥。

1. 同步 Cargo 工作区、前端和 Tauri 版本，更新 [发布说明](client/release/notes.md)。
2. 在仓库根目录执行 `pwsh -File .\client\release\build.ps1`。脚本在 `client/target/publish/v<版本号>/` 生成安装包、分离签名、`latest.json` 和 `SHA256SUMS.txt`。用相同版本的 Tauri Updater 验证安装包，并确认篡改字节、伪造版本都会被拒绝。
3. 将这四份文件一同上传到对应 GitHub Release 草稿，核对标签和校验值后发布为最新正式版。不要改动生成的文件名或发布地址。保留原公钥，以便已安装客户端验证后续版本。
4. 发布后在客户端目录执行 `cargo test --locked -p lingkong --bin lingkong updates::tests::verify_published_package -- --ignored --exact`。这个测试模拟旧版本查询正式更新源，下载安装包并验签，不会执行安装。

## 项目结构

| 目录 | 职责 |
| --- | --- |
| [client/src/](client/src/) | Svelte 桌面与浏览器界面，提供屏幕预览、设备管理和会话记录 |
| [client/src-tauri/](client/src-tauri/) | Tauri 桌面宿主、本机接口和中继客户端 |
| [client/ssh/](client/ssh/) | 本机 Go 辅助程序，负责 SSH 认证、中继兼容、只读查询和人工终端 |
| [client/crates/](client/crates/) | Rust 桌面控制引擎、独立 Web 服务、共享 SSH 会话、MCP 和命令行工具 |
| [server/](server/) | 可选的 Rust 中继服务，通过 WebSocket 转发跨设备请求与响应 |
| [shared/lingkong-protocol/](shared/lingkong-protocol/) | 客户端和中继共用的二进制帧与压缩协议 |
