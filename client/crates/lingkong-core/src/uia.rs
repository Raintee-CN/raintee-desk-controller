use anyhow::Result;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
    UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_HyperlinkControlTypeId,
    UIA_IsOffscreenPropertyId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::VARIANT;

use crate::state::SomElement;
use crate::window_mgr::RedactedRegion;

const TARGET_CONTROL_TYPES: [i32; 9] = [
    UIA_ButtonControlTypeId.0,
    UIA_EditControlTypeId.0,
    UIA_HyperlinkControlTypeId.0,
    UIA_TabItemControlTypeId.0,
    UIA_MenuItemControlTypeId.0,
    UIA_CheckBoxControlTypeId.0,
    UIA_RadioButtonControlTypeId.0,
    UIA_ComboBoxControlTypeId.0,
    UIA_ListItemControlTypeId.0,
];

fn control_type_label(ctrl_id: i32) -> Option<&'static str> {
    if ctrl_id == UIA_ButtonControlTypeId.0 {
        Some("Button")
    } else if ctrl_id == UIA_EditControlTypeId.0 {
        Some("Input")
    } else if ctrl_id == UIA_HyperlinkControlTypeId.0 {
        Some("Link")
    } else if ctrl_id == UIA_TabItemControlTypeId.0 {
        Some("Tab")
    } else if ctrl_id == UIA_MenuItemControlTypeId.0 {
        Some("Menu")
    } else if ctrl_id == UIA_CheckBoxControlTypeId.0 {
        Some("CheckBox")
    } else if ctrl_id == UIA_RadioButtonControlTypeId.0 {
        Some("Radio")
    } else if ctrl_id == UIA_ComboBoxControlTypeId.0 {
        Some("ComboBox")
    } else if ctrl_id == UIA_ListItemControlTypeId.0 {
        Some("ListItem")
    } else {
        None
    }
}

/// Builds a server-side Windows UIAutomation compound condition:
/// (ControlType IN TARGET_CONTROL_TYPES) AND (IsOffscreen == false)
/// Filters directly inside the UIA provider C++ process — 3-5x faster and avoids truncating bottom controls!
unsafe fn build_interactive_condition(uia: &IUIAutomation) -> Result<IUIAutomationCondition> {
    let mut acc: Option<IUIAutomationCondition> = None;
    for &ct in &TARGET_CONTROL_TYPES {
        let v = VARIANT::from(ct);
        if let Ok(c) = unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &v) } {
            acc = match acc {
                None => Some(c),
                Some(prev) => Some(unsafe { uia.CreateOrCondition(&prev, &c) }?),
            };
        }
    }
    let or_cond = acc.ok_or_else(|| anyhow::anyhow!("Empty UIA control condition"))?;
    let on_screen_val = VARIANT::from(false);
    let visible_cond =
        unsafe { uia.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &on_screen_val) }?;
    let combined = unsafe { uia.CreateAndCondition(&or_cond, &visible_cond) }?;
    Ok(combined)
}

pub fn extract_som_elements(
    bounds_x: i32,
    bounds_y: i32,
    bounds_w: u32,
    bounds_h: u32,
    redacted: &[RedactedRegion],
    max_elements: usize,
) -> Result<Vec<SomElement>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return Ok(Vec::new());
        }
        let root = match uia.ElementFromHandle(fg) {
            Ok(el) => el,
            Err(_) => return Ok(Vec::new()),
        };

        let cond = match build_interactive_condition(&uia) {
            Ok(c) => c,
            Err(_) => uia.CreateTrueCondition()?,
        };
        let all = match root.FindAll(TreeScope_Descendants, &cond) {
            Ok(arr) => arr,
            Err(_) => return Ok(Vec::new()),
        };

        let len = all.Length().unwrap_or(0).min(1200);
        let mut out: Vec<SomElement> = Vec::new();
        let right_lim = bounds_x + bounds_w as i32;
        let bottom_lim = bounds_y + bounds_h as i32;

        for idx in 0..len {
            if out.len() >= max_elements {
                break;
            }
            let Ok(el) = all.GetElement(idx) else {
                continue;
            };
            let Ok(ctrl_type) = el.CurrentControlType() else {
                continue;
            };
            let Some(role) = control_type_label(ctrl_type.0) else {
                continue;
            };
            let Ok(rect) = el.CurrentBoundingRectangle() else {
                continue;
            };
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 10 || h < 10 || (w > (bounds_w as i32 - 20) && h > (bounds_h as i32 - 20)) {
                continue;
            }
            if rect.right <= bounds_x
                || rect.left >= right_lim
                || rect.bottom <= bounds_y
                || rect.top >= bottom_lim
            {
                continue;
            }
            let cx = rect.left + w / 2;
            let cy = rect.top + h / 2;

            if redacted
                .iter()
                .any(|r| cx >= r.x && cx < r.x + r.width && cy >= r.y && cy < r.y + r.height)
            {
                continue;
            }

            if out
                .iter()
                .any(|prev| (prev.center_x - cx).abs() < 8 && (prev.center_y - cy).abs() < 8)
            {
                continue;
            }

            let raw_name = el.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            let clean_name: String = raw_name.trim().chars().take(42).collect();

            out.push(SomElement {
                tag_id: (out.len() + 1) as u32,
                role: role.to_string(),
                name: clean_name,
                x: rect.left,
                y: rect.top,
                width: w,
                height: h,
                center_x: cx,
                center_y: cy,
            });
        }

        Ok(out)
    }
}
