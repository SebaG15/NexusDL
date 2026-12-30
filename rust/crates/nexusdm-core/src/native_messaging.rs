//! Native Messaging framing: 32-bit little-endian length followed by UTF-8 JSON.
//!
//! The browser host (`nexusdm bridge`) writes only these frames to stdout. Every
//! log or diagnostic goes to stderr.

use serde_json::Value;
use std::io::{self, Read, Write};

pub const NATIVE_HOST_NAME: &str = "com.nexusdm.bridge";
/// Chrome/WebExtension maximum host -> browser message size is 1 MiB.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

pub fn encode_frame(value: &Value) -> io::Result<Vec<u8>> {
    let payload = serde_json::to_vec(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    if payload.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("native message too large: {} bytes", payload.len()),
        ));
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

pub fn write_frame<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let frame = encode_frame(value)?;
    writer.write_all(&frame)?;
    writer.flush()
}

/// Reads one frame. Returns `Ok(None)` on a clean EOF before a new frame.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < len_buf.len() {
        match reader.read(&mut len_buf[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated native message length",
                ))
            }
            Ok(n) => read += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }

    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty native message",
        ));
    }
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("native message too large: {len} bytes"),
        ));
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    let value = serde_json::from_slice::<Value>(&payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_length_prefix_as_little_endian() {
        let value = json!({"ok": true});
        let frame = encode_frame(&value).unwrap();
        let len = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
        assert_eq!(len, frame.len() - 4);
        let decoded: Value = serde_json::from_slice(&frame[4..]).unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn roundtrips_multiple_frames_and_clean_eof() {
        let values = vec![
            json!({"type": "ping"}),
            json!({"url": "https://example.com/a.zip", "suggested_filename": "a.zip"}),
        ];
        let mut buffer = Vec::new();
        for value in &values {
            write_frame(&mut buffer, value).unwrap();
        }
        let mut cursor = io::Cursor::new(buffer);
        for expected in &values {
            assert_eq!(read_frame(&mut cursor).unwrap().as_ref(), Some(expected));
        }
        assert!(read_frame(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn rejects_truncated_and_oversized_frames() {
        let truncated = io::Cursor::new(vec![1, 0, 0]);
        assert_eq!(
            read_frame(&mut { truncated }).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );

        let mut oversized = Vec::new();
        oversized.extend_from_slice(&((MAX_MESSAGE_BYTES as u32) + 1).to_le_bytes());
        let err = read_frame(&mut io::Cursor::new(oversized)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn rejects_invalid_json_payload() {
        let payload = b"not json";
        let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(payload);
        let err = read_frame(&mut io::Cursor::new(frame)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
