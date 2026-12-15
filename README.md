# LingKong 灵控

**让 AI 通过 MCP 查看和操作 Windows 桌面。**

LingKong 是一款面向 AI 助手的桌面远控程序。它通过模型上下文协议（MCP）提供截图、窗口管理和键鼠操作等工具。AI 助手可以在本机执行任务，也可以通过中继操作你已获授权的远程电脑。

**作者** Raintee　·　**平台** Windows　·　**许可证** [MIT](LICENSE)

## AI 如何操作桌面

接入支持 MCP 的 AI 助手后，你可以直接用自然语言描述任务。

> 请找到本机已打开的记事本。如果当前文档是空白的，就输入“本周计划”并截图给我确认，先不要保存。如果已有内容，就停下来。

AI 助手可以先查询窗口列表，定位记事本，再通过截图确认当前文档。灵控可以在截图上为按钮、输入框等控件标注编号，AI 据此选择控件、输入文字，再次截图检查结果。

任务由 AI 助手规划，灵控负责执行工具调用。屏幕边缘的光效和状态提示会告诉你 AI 正在观察、操作，还是已暂停。

## 接入 AI 助手

**本机使用无需启动中继服务。** 首次运行时，灵控默认以本机为操作目标。

1. 将 `lingkong.exe` 和 `lingkong-mcp.exe` 放在同一目录，启动 `lingkong.exe`。
2. 打开「安全护栏」，在「MCP 客户端一键接入配置」中点击「复制 JSON」。
3. 将 `lingkong` 配置合并到 AI 助手的 MCP 设置中，重新加载工具列表。该配置通过标准输入输出（stdio）启动 `lingkong-mcp.exe`。
4. 首次连接时，可以让 AI 只列出本机当前可见的窗口，确认它能够读取桌面状态。

## 跨设备远控

两台电脑都运行灵控客户端时，可以通过[中继服务](server/)连接。中继默认关闭，客户端没有内置公网中继地址。

1. 在两台电脑的「设备互联 → 高级/中继设置」中填入同一个可信中继地址。
2. 在被控端勾选「启动时连接中继」，等待界面显示「云中继已在线」。
3. 在控制端输入被控端显示的识别码和 6 位临时验证码，点击「立即连接」。

连接后，AI 的桌面工具默认作用于当前选中的设备。需要恢复本机操作时，在「设备互联」中选择「切回本机」。

## 人工接管与隐私

- **中断操作**　按 `Ctrl + Alt + Esc`，或在接管期间快速连按两次 `Esc`，可中断当前会话。
- **鼠标礼让**　开启「物理晃动鼠标自动礼让」后，大幅移动鼠标可以暂停 AI 操作。
- **仅观屏**　在被控端启用后，远程用户仍可查看画面和窗口列表，无法通过灵控操作键鼠。
- **隐私打码**　可设置窗口匹配规则，在截图中遮挡匹配到的窗口。

## MCP 工具

`lingkong-mcp.exe` 提供 9 个工具。除设备管理外，其余工具都可以通过 `device` 指定目标设备。省略时使用当前目标，传入 `local` 表示本机。

| 工具 | 用途 |
| --- | --- |
| `cua_device_manage` | 列出、连接、切换或移除设备，检查连通性 |
| `cua_session_control` | 开始、暂停、恢复或结束会话，查询当前状态 |
| `cua_screenshot` | 截取显示器画面或局部区域，可叠加坐标网格或控件编号 |
| `cua_click_element` | 按截图中的控件编号点击按钮或输入框 |
| `cua_mouse_action` | 移动鼠标、点击、拖拽或滚动 |
| `cua_keyboard_action` | 输入文本、按键或发送组合快捷键 |
| `cua_window_manage` | 列出、激活、最小化、最大化或还原窗口 |
| `cua_privacy_shield` | 查看和管理隐私打码规则 |
| `cua_flight_log` | 查询历史会话及操作记录 |

## 从源码运行客户端

构建环境需要支持 Edition 2024 的 Rust 工具链、对应的链接器、WebView2、Node.js 和 pnpm。在 Windows 上从项目根目录打开 PowerShell，运行以下命令。

```powershell
Set-Location .\client
pnpm install --frozen-lockfile
pnpm run build
cargo build --workspace --locked
.\target\debug\lingkong.exe
```

构建完成后，桌面客户端、MCP 程序和命令行工具会一起生成在 `client/target/debug/` 中。在 `client/` 下运行 `.\target\debug\lingkong-cli.exe --help` 可查看命令行用法。

## 项目结构

| 目录 | 职责 |
| --- | --- |
| [client/src/](client/src/) | Svelte 桌面界面，提供屏幕预览、设备管理和会话记录 |
| [client/src-tauri/](client/src-tauri/) | Tauri 桌面宿主、本机接口和中继客户端 |
| [client/crates/](client/crates/) | Rust 桌面控制引擎、MCP 桥接程序和命令行工具 |
| [server/](server/) | 可选的 Python 中继服务，通过 WebSocket 转发跨设备请求与响应 |
