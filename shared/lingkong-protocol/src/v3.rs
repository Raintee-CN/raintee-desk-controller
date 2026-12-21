//! LK3: one persistent socket per lane. Metadata is JSON, JPEG bytes are never base64 on the wire.
use serde_json::Value;

pub const LANES: [&str; 3] = ["video", "input", "mcp"];
pub const MAX_HEADER: usize = 32 * 1024;
pub fn pack(meta: &Value, jpeg: &[u8]) -> Option<Vec<u8>> {
    let head = serde_json::to_vec(meta).ok()?;
    if head.len() > MAX_HEADER || jpeg.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut b = Vec::with_capacity(8 + head.len() + jpeg.len());
    b.extend_from_slice(b"LK3F");
    b.extend_from_slice(&(head.len() as u32).to_be_bytes());
    b.extend_from_slice(&head);
    b.extend_from_slice(jpeg);
    Some(b)
}

pub fn split(frame: &[u8]) -> Option<(Value, &[u8])> {
    let data = frame.strip_prefix(b"LK3F")?;
    let n = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    if n > MAX_HEADER {
        return None;
    }
    let head: Value = serde_json::from_slice(data.get(4..4 + n)?).ok()?;
    let jpeg = &data[4 + n..];
    (head.is_object() && jpeg.len() <= 8 * 1024 * 1024).then_some((head, jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_jpeg_frame() {
        let m = serde_json::json!({"monitor":1,"frame":8487,"revision":8});
        let jpeg = b"\xff\xd8\x00\xff\xd9";
        let b = pack(&m, jpeg).unwrap();
        assert_eq!(split(&b), Some((m, &jpeg[..])));
        for n in 0..8 {
            assert!(split(&b[..n]).is_none());
        }
        assert!(split(b"LK3F\xff\xff\xff\xff").is_none());
    }
}
