## 灵控 v0.17.5 · 修复后台远控 AI 暂停自锁与状态诊断

- 修复远程后台 MCP 会话中 AI 调用 `cua_session_control(action="pause")` 会把自己锁进 `Paused` 并在 60 秒后触发 `suspended` 的自锁问题；后台模式改为提示使用 `stop` 释放会话，不再锁死。
- 区分「人工暂停 / 接管」与「被控端已挂起后台自动连接 (`suspended`)」的报错提示，直接给出精确解锁指引（主控端点击「观屏」并由被控端允许，或重启被控端）。
- 允许 `cua_session_control(action="status")` 在远程暂停或挂起状态下正常返回诊断信息，不再被硬拦截。
- Windows 安装包 **LingKong-v0.17.5-windows-x64-setup.exe** 包含 Desktop、MCP、CLI 与 SSH 辅助程序，保留原有配置。
