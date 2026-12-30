use serde_json::{Value, json};

pub fn mcp_tools_schema() -> Value {
    json!([
        {
            "name": "cua_session_control",
            "description": "开启、切换状态、暂停、恢复或结束 LingKong（灵控）AI 电脑接管会话。接管期间显示屏幕边框、操作状态和紧急停止提示。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["start", "thinking", "controlling", "pause", "resume", "stop", "status"],
                        "description": "会话控制动作"
                    },
                    "status_text": {
                        "type": "string",
                        "description": "显示在接管状态条上的中文动作描述"
                    }
                },
                "required": ["action"]
            }
        },
        {
            "name": "cua_screenshot",
            "description": "对指定显示器（或局部区域 1:1 高清放大）进行超高速截图，默认隐藏接管状态提示，默认绘制高对比度 AI 专属准星光标与坐标牌，支持叠加坐标网格 (grid) 或 UIAutomation 智能控件编号 (som)，敏感隐私窗口自动打码。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "monitor": { "type": "integer", "default": 0, "description": "显示器索引（0 为主显示器）" },
                    "format": { "type": "string", "enum": ["jpeg", "webp", "png"], "default": "jpeg", "description": "编码格式：默认高压缩 jpeg（省 5-10 倍带宽），需要无损时选 webp 或 png" },
                    "max_width": { "type": "integer", "default": 1280, "description": "输出图像最大宽度像素（默认 1280；AI 可自由指定分辨率：如 800-1024 极省流，或 1920/2560/3840 获取更高清晰度）" },
                    "quality": { "type": "integer", "default": 75, "description": "JPEG 压缩质量（30-95，默认本机 75 / 远程自适应 70；AI 可按需调整）" },
                    "draw_cursor": { "type": "boolean", "default": true, "description": "是否在截图上绘制 AI 特殊样式光标与坐标" },
                    "overlay": {
                        "type": "string",
                        "enum": ["none", "grid", "som"],
                        "default": "none",
                        "description": "视觉辅助层：none 无叠加，grid 叠加坐标标尺网格，som 自动识别可交互按钮/输入框并标注数字编号 [1][2]..."
                    },
                    "region": {
                        "type": "object",
                        "description": "可选：1:1 原分辨率局部裁剪放大区域（物理桌面坐标），适用于密集表格或微小图标精准定位",
                        "properties": {
                            "x": { "type": "integer" },
                            "y": { "type": "integer" },
                            "width": { "type": "integer" },
                            "height": { "type": "integer" }
                        },
                        "required": ["x", "y", "width", "height"]
                    }
                }
            }
        },
        {
            "name": "cua_mouse_action",
            "description": "操纵鼠标执行平滑移动、单击、双击、右键、中键、拖拽或滚轮滚动，支持物理屏幕坐标、截图图像像素坐标或 [0,1000] 归一化坐标，并在目标显示器实时呈现贝塞尔轨迹与点击波纹。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["move", "click", "double_click", "right_click", "middle_click", "drag", "scroll"]
                    },
                    "x": { "type": "number", "description": "目标 X 坐标" },
                    "y": { "type": "number", "description": "目标 Y 坐标" },
                    "end_x": { "type": "number", "description": "拖拽终点 X 坐标 (仅 drag 需要)" },
                    "end_y": { "type": "number", "description": "拖拽终点 Y 坐标 (仅 drag 需要)" },
                    "scroll_delta": { "type": "integer", "description": "滚轮刻度（正数向上，负数向下，如 -3）" },
                    "coord_space": {
                        "type": "string",
                        "enum": ["screen", "image", "normalized_1000"],
                        "default": "image",
                        "description": "坐标系：image 对应最近一次截图（含局部裁剪图）像素，normalized_1000 对应 0..1000 归一化坐标，screen 为物理桌面绝对像素"
                    },
                    "monitor": { "type": "integer", "default": 0 },
                    "smooth": { "type": "boolean", "default": true, "description": "是否启用拟人三次贝塞尔平滑移动轨迹" },
                    "caption": { "type": "string", "description": "可选的操作意图说明，显示在接管状态条上" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "cua_click_element",
            "description": "配合 cua_screenshot(overlay='som') 使用：直接传入控件数字编号 tag_id 即可精准点击对应按钮或输入框中心。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tag_id": { "type": "integer", "description": "SoM 截图上标注的数字编号，如 1, 2, 3" },
                    "button": { "type": "string", "enum": ["left", "right", "double"], "default": "left" }
                },
                "required": ["tag_id"]
            }
        },
        {
            "name": "cua_keyboard_action",
            "description": "向当前焦点窗口输入中英文/Emoji 文本或发送组合快捷键（如 ['ctrl', 's']）。可在完整显示模式中开启输入数量提示。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["type", "hotkey", "press"] },
                    "text": { "type": "string", "description": "当 action='type' 时要输入的完整文本（完美支持中文与特殊符号）" },
                    "keys": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "当 action='hotkey' 或 'press' 时的按键列表，例如 ['ctrl', 'shift', 'p'] 或 ['enter']"
                    }
                },
                "required": ["action"]
            }
        },
        {
            "name": "cua_window_manage",
            "description": "列举当前桌面可见窗口，或按标题/进程名/PID 将指定窗口置顶激活、最小化、最大化。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "focus", "minimize", "maximize", "restore"] },
                    "query": { "type": "string", "description": "窗口标题关键词、进程名或 PID（list 时可省略）" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "cua_privacy_shield",
            "description": "管理隐私窗口保护护盾规则（自动持久化保存）：匹配到的敏感窗口在截图中自动马赛克打码，且禁止 AI 点击。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove", "set_enabled"] },
                    "pattern": { "type": "string", "description": "新增或移除的窗口标题/进程名匹配词" },
                    "enabled": { "type": "boolean", "description": "全局启用或关闭隐私护盾" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "cua_flight_log",
            "description": "列出本机操作记录，或读取指定会话的审计事件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list_sessions", "get_events"] },
                    "session_id": { "type": "string", "description": "会话 ID（省略则读取当前会话）" },
                    "limit": { "type": "integer", "default": 30 }
                },
                "required": ["action"]
            }
        }
    ])
}
