//! WebSocket binary v2. Both ends use the same framing and compression rules.
pub mod v3;
use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
use serde_json::Value;
use std::io::{Read, Write};

pub const MAX_MESSAGE: usize = 32 * 1024 * 1024;
pub const COMPRESS_MIN_BYTES: usize = 1024;

/// [u32 BE metadata length][JSON metadata][raw or zlib body].
pub fn encode_binary_frame(mut meta: Value, body: &[u8]) -> Vec<u8> {
    let compressed = if body.len() >= COMPRESS_MIN_BYTES {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(body)
            .and_then(|_| enc.finish())
            .ok()
            .filter(|z| z.len() + 64 < body.len())
    } else {
        None
    };
    meta["compressed"] = Value::Bool(compressed.is_some());
    let payload = compressed.as_deref().unwrap_or(body);
    let metadata = serde_json::to_vec(&meta).expect("JSON metadata");
    let mut buf = Vec::with_capacity(4 + metadata.len() + payload.len());
    buf.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
    buf.extend_from_slice(&metadata);
    buf.extend_from_slice(payload);
    buf
}

pub fn decode_binary_frame(data: &[u8]) -> Option<(Value, Vec<u8>)> {
    let n = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let rest = &data[4..];
    let meta: Value = serde_json::from_slice(rest.get(..n)?).ok()?;
    if !meta.is_object() {
        return None;
    }
    let payload = &rest[n..];
    let body = if meta["compressed"] == true && !payload.is_empty() {
        let mut raw = Vec::new();
        ZlibDecoder::new(payload)
            .take(MAX_MESSAGE as u64 + 1)
            .read_to_end(&mut raw)
            .ok()?;
        raw
    } else {
        payload.to_vec()
    };
    (body.len() <= MAX_MESSAGE).then_some((meta, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn compressed_and_raw() {
        for data in [vec![], vec![0, 255, 0], vec![1; 1024 * 32]] {
            let frame = encode_binary_frame(json!({"req_id":"r"}), &data);
            let (meta, out) = decode_binary_frame(&frame).unwrap();
            assert_eq!(meta["req_id"], "r");
            assert_eq!(meta["compressed"], data.len() >= 1024);
            assert_eq!(out, data);
        }
    }
    #[test]
    fn invalid_frames() {
        for f in [
            &b""[..],
            &[255; 4],
            b"\x00\x00\x00\x02{",
            b"\x00\x00\x00\x02[]",
        ] {
            assert!(decode_binary_frame(f).is_none());
        }
    }
}
