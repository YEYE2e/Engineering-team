use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

pub const DEFAULT_MAX_FRAME_BYTES: usize = 1024 * 1024; // 1 MiB
pub const DEFAULT_MAX_REASSEMBLED_BYTES: usize = 64 * 1024 * 1024; // 64 MiB

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("invalid JSON frame: {0}")]
    InvalidJson(#[from] serde_json::Error),

    #[error("outbound frame exceeds max_frame_bytes ({len} > {max})")]
    OutboundTooLarge { len: usize, max: usize },

    #[error("inbound frame exceeds max_frame_bytes ({len} > {max})")]
    InboundTooLarge { len: usize, max: usize },

    #[error("protocol v2 chunk error: {0}")]
    ChunkProtocol(String),

    #[error("reassembled frame exceeds max_reassembled_bytes ({len} > {max})")]
    ReassembledTooLarge { len: usize, max: usize },

    #[error("invalid base64 in rpc_chunk: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("invalid UTF-8 in reassembled frame: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
}

#[derive(Debug)]
struct ChunkAssembly {
    chunk_id: String,
    count: usize,
    expected_index: usize,
    declared_byte_length: usize,
    buffer: Vec<u8>,
}

/// Stateful JSONL + Protocol v2 `rpc_chunk` frame decoder.
#[derive(Debug)]
pub struct OmpFrameDecoder {
    max_reassembled_bytes: usize,
    v2_enabled: bool,
    pending: Option<ChunkAssembly>,
}

impl Default for OmpFrameDecoder {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_REASSEMBLED_BYTES)
    }
}

impl OmpFrameDecoder {
    pub fn new(max_reassembled_bytes: usize) -> Self {
        Self {
            max_reassembled_bytes,
            v2_enabled: false,
            pending: None,
        }
    }

    pub fn set_v2_enabled(&mut self, enabled: bool) {
        self.v2_enabled = enabled;
    }

    pub fn set_max_reassembled_bytes(&mut self, max: usize) {
        self.max_reassembled_bytes = max;
    }

    pub fn has_pending_chunk(&self) -> bool {
        self.pending.is_some()
    }

    pub fn clear_pending(&mut self) {
        self.pending = None;
    }

    /// Feeds one trimmed JSONL line from OMP stdout.
    /// Returns `Ok(Some(Value))` when a complete logical JSON frame is ready,
    /// or `Ok(None)` when buffering an `rpc_chunk` sequence.
    pub fn feed_line(&mut self, line: &str) -> Result<Option<Value>, FrameError> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }

        let val: Value = serde_json::from_str(trimmed)?;
        let frame_type = val.get("type").and_then(Value::as_str);

        if frame_type == Some("rpc_chunk") {
            if !self.v2_enabled {
                return Err(FrameError::ChunkProtocol(
                    "received rpc_chunk before protocol v2 negotiation".into(),
                ));
            }
            return self.handle_chunk(&val);
        }

        if self.pending.is_some() {
            self.pending = None;
            return Err(FrameError::ChunkProtocol(
                "non-chunk frame interleaved inside active rpc_chunk sequence".into(),
            ));
        }

        Ok(Some(val))
    }

    fn handle_chunk(&mut self, val: &Value) -> Result<Option<Value>, FrameError> {
        let chunk_id = val
            .get("chunkId")
            .and_then(Value::as_str)
            .ok_or_else(|| FrameError::ChunkProtocol("missing chunkId".into()))?;
        let index = val
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| FrameError::ChunkProtocol("missing index".into()))?
            as usize;
        let count = val
            .get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| FrameError::ChunkProtocol("missing count".into()))?
            as usize;
        let byte_length = val
            .get("byteLength")
            .and_then(Value::as_u64)
            .ok_or_else(|| FrameError::ChunkProtocol("missing byteLength".into()))?
            as usize;
        let data_b64 = val
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| FrameError::ChunkProtocol("missing data".into()))?;

        if count == 0 {
            return Err(FrameError::ChunkProtocol("chunk count must be >= 1".into()));
        }
        if byte_length > self.max_reassembled_bytes {
            self.pending = None;
            return Err(FrameError::ReassembledTooLarge {
                len: byte_length,
                max: self.max_reassembled_bytes,
            });
        }

        let decoded = STANDARD.decode(data_b64)?;

        let assembly = match self.pending.as_mut() {
            None => {
                if index != 0 {
                    return Err(FrameError::ChunkProtocol(format!(
                        "expected chunk index 0 for new sequence '{chunk_id}', got {index}"
                    )));
                }
                self.pending = Some(ChunkAssembly {
                    chunk_id: chunk_id.to_string(),
                    count,
                    expected_index: 0,
                    declared_byte_length: byte_length,
                    buffer: Vec::with_capacity(byte_length.min(1024 * 1024)),
                });
                self.pending.as_mut().expect("just inserted")
            }
            Some(existing) => {
                if existing.chunk_id != chunk_id {
                    let prev_id = existing.chunk_id.clone();
                    self.pending = None;
                    return Err(FrameError::ChunkProtocol(format!(
                        "interleaved chunkId '{chunk_id}' during '{prev_id}'"
                    )));
                }
                if existing.count != count || existing.declared_byte_length != byte_length {
                    self.pending = None;
                    return Err(FrameError::ChunkProtocol(
                        "inconsistent count or byteLength in rpc_chunk sequence".into(),
                    ));
                }
                if existing.expected_index != index {
                    let exp = existing.expected_index;
                    self.pending = None;
                    return Err(FrameError::ChunkProtocol(format!(
                        "out-of-order chunk index {index}, expected {exp}"
                    )));
                }
                existing
            }
        };

        let new_len = assembly.buffer.len() + decoded.len();
        if new_len > self.max_reassembled_bytes {
            self.pending = None;
            return Err(FrameError::ReassembledTooLarge {
                len: new_len,
                max: self.max_reassembled_bytes,
            });
        }

        assembly.buffer.extend_from_slice(&decoded);
        assembly.expected_index += 1;

        if assembly.expected_index == assembly.count {
            let completed = self.pending.take().expect("pending assembly");
            if completed.buffer.len() != completed.declared_byte_length {
                return Err(FrameError::ChunkProtocol(format!(
                    "reassembled byteLength mismatch: got {}, declared {}",
                    completed.buffer.len(),
                    completed.declared_byte_length
                )));
            }
            let text = String::from_utf8(completed.buffer)?;
            let parsed: Value = serde_json::from_str(&text)?;
            return Ok(Some(parsed));
        }

        Ok(None)
    }
}

/// Validates raw inbound bytes as UTF-8, returning `FrameError::Utf8` on invalid sequences.
pub fn validate_utf8_line(bytes: Vec<u8>) -> Result<String, FrameError> {
    Ok(String::from_utf8(bytes)?)
}

/// Encodes an inbound command as a single JSONL line within `max_frame_bytes`.
pub fn encode_jsonl<T: Serialize>(value: &T, max_frame_bytes: usize) -> Result<String, FrameError> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    if line.len() > max_frame_bytes {
        return Err(FrameError::OutboundTooLarge {
            len: line.len(),
            max: max_frame_bytes,
        });
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reassembles_v2_chunks_and_rejects_interleaved() {
        let payload = serde_json::to_string(&json!({
            "type": "response",
            "command": "get_messages",
            "success": true,
            "data": { "text": "hello-world-chunked" }
        }))
        .unwrap();
        let bytes = payload.as_bytes();
        let mid = bytes.len() / 2;
        let c0 = STANDARD.encode(&bytes[..mid]);
        let c1 = STANDARD.encode(&bytes[mid..]);

        let mut dec = OmpFrameDecoder::default();
        dec.set_v2_enabled(true);

        let f0 = json!({
            "type": "rpc_chunk",
            "chunkId": "c-1",
            "index": 0,
            "count": 2,
            "byteLength": bytes.len(),
            "data": c0
        })
        .to_string();
        let f1 = json!({
            "type": "rpc_chunk",
            "chunkId": "c-1",
            "index": 1,
            "count": 2,
            "byteLength": bytes.len(),
            "data": c1
        })
        .to_string();

        assert!(dec.feed_line(&f0).unwrap().is_none());
        let out = dec.feed_line(&f1).unwrap().expect("reassembled frame");
        assert_eq!(out["command"], "get_messages");
        assert_eq!(out["data"]["text"], "hello-world-chunked");

        // Interleaved non-chunk frame should error
        assert!(dec.feed_line(&f0).unwrap().is_none());
        assert!(dec.feed_line(r#"{"type":"ready"}"#).is_err());
    }

    #[test]
    fn rejects_pre_v2_chunk_invalid_utf8_and_oversized_frames() {
        let mut dec = OmpFrameDecoder::new(32);
        let chunk = json!({
            "type": "rpc_chunk",
            "chunkId": "c-pre",
            "index": 0,
            "count": 1,
            "byteLength": 2,
            "data": STANDARD.encode("{}")
        })
        .to_string();
        // Pre-v2 must fail
        assert!(matches!(
            dec.feed_line(&chunk),
            Err(FrameError::ChunkProtocol(_))
        ));

        dec.set_v2_enabled(true);

        // Oversized declared byteLength must fail
        let huge = json!({
            "type": "rpc_chunk",
            "chunkId": "c-huge",
            "index": 0,
            "count": 1,
            "byteLength": 1024,
            "data": STANDARD.encode("{}")
        })
        .to_string();
        assert!(matches!(
            dec.feed_line(&huge),
            Err(FrameError::ReassembledTooLarge { .. })
        ));

        // Invalid UTF-8 bytes inside reassembled chunk must fail with FrameError::Utf8
        let bad_utf8 = json!({
            "type": "rpc_chunk",
            "chunkId": "c-utf8",
            "index": 0,
            "count": 1,
            "byteLength": 2,
            "data": STANDARD.encode([0xff_u8, 0xfe_u8])
        })
        .to_string();
        assert!(matches!(dec.feed_line(&bad_utf8), Err(FrameError::Utf8(_))));

        // Outbound frame exceeding max_frame_bytes must fail
        assert!(matches!(
            encode_jsonl(&json!({"msg": "0123456789abcdef"}), 8),
            Err(FrameError::OutboundTooLarge { .. })
        ));

        // Raw invalid UTF-8 line helper must fail
        assert!(matches!(
            validate_utf8_line(vec![0xff, 0xfe]),
            Err(FrameError::Utf8(_))
        ));
    }
}
