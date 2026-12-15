use std::sync::Arc;
use std::time::Duration;

use lingkong_core::capture::{OverlayAnnotation, ScreenshotOptions, capture_annotated_sync};
use lingkong_core::dpi::list_monitors;
use lingkong_core::input::{MouseButtonKind, click_mouse, move_mouse, scroll_mouse};
use lingkong_core::state::{HudEvent, LingKongState, TakeoverMode};

pub async fn run_live_demo_choreography(state: Arc<LingKongState>) -> anyhow::Result<()> {
    let monitors = list_monitors()?;
    let mon = monitors.first().cloned().unwrap();
    let cx = mon.x + (mon.width as i32) / 2;
    let cy = mon.y + (mon.height as i32) / 2;

    state.set_session_mode(
        true,
        TakeoverMode::Thinking,
        Some("🔍 灵控 AI 正在观察屏幕布局并规划桌面操作路径…".into()),
        true,
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;

    if matches!(
        state.mode_fast(),
        TakeoverMode::Blocked | TakeoverMode::Yielded
    ) {
        return Ok(());
    }

    state.set_session_mode(
        true,
        TakeoverMode::Controlling,
        Some("🟠 灵控已接管鼠标 · 正在执行贝塞尔平滑巡航演示".into()),
        false,
    );
    tokio::time::sleep(Duration::from_millis(450)).await;

    let waypoints = [
        (
            cx - 260,
            cy - 150,
            "left",
            "🤖 巡航节点 1 · 模拟左键精准点击",
        ),
        (
            cx + 260,
            cy - 130,
            "right",
            "🤖 巡航节点 2 · 模拟右键视觉涟漪",
        ),
        (
            cx + 180,
            cy + 160,
            "double",
            "🤖 巡航节点 3 · 模拟双击脉冲波纹",
        ),
        (
            cx - 180,
            cy + 140,
            "scroll",
            "🤖 巡航节点 4 · 模拟滚轮浏览与快捷键回显",
        ),
    ];

    for (wx, wy, kind, label) in waypoints {
        if state.mode_fast() != TakeoverMode::Controlling {
            return Ok(());
        }
        state.record_action_caption(label);
        move_mouse(&state, wx, wy, true).await?;
        let _ = state.events_tx.send(HudEvent::MouseRipple {
            x: wx,
            y: wy,
            kind: kind.to_string(),
        });
        if kind == "scroll" {
            let _ = scroll_mouse(&state, None, None, -2).await;
            let _ = state.events_tx.send(HudEvent::KeystrokeToast {
                label: "⌨ Ctrl + Shift + K (演练回显)".into(),
            });
        }
        tokio::time::sleep(Duration::from_millis(650)).await;
    }

    if state.mode_fast() == TakeoverMode::Controlling {
        state.record_action_caption("📸 正在生成带 AI 专属准星与 SoM 智能标注的高清截图…");
        move_mouse(&state, cx, cy, true).await?;
        let st_clone = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            capture_annotated_sync(
                &st_clone,
                &ScreenshotOptions {
                    monitor: 0,
                    format: "jpeg".into(),
                    max_width: Some(1280),
                    quality: Some(75),
                    draw_cursor: true,
                    overlay: OverlayAnnotation::Som,
                    region: None,
                },
            )
        })
        .await;
        let _ = click_mouse(&state, None, None, MouseButtonKind::Left, false, false);
        tokio::time::sleep(Duration::from_millis(800)).await;
    }

    if state.mode_fast() == TakeoverMode::Controlling {
        state.set_session_mode(
            false,
            TakeoverMode::Idle,
            Some("✅ 演练完成 · 飞行记录与特殊光标截图已归档".into()),
            false,
        );
    }
    Ok(())
}
