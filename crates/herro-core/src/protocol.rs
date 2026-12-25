//! Bounded, explicitly little-endian frames shared with the inference child.
use serde_json::Value;
use std::io::{Read, Write};

pub const VERSION: u64 = 1;
pub const MAX_HEADER_BYTES: usize = 65_536;
pub const MAX_AUDIO_SAMPLES: usize = 24 * 16_000;
pub const MAX_PAYLOAD_BYTES: usize = MAX_AUDIO_SAMPLES * 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub header: Value,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn control(header: Value) -> Self {
        Self {
            header,
            payload: Vec::new(),
        }
    }
}

fn read_exact_context(reader: &mut impl Read, data: &mut [u8], part: &str) -> Result<(), String> {
    reader
        .read_exact(data)
        .map_err(|e| format!("inference protocol {part}: {e}"))
}

/// None means a clean EOF between complete frames; partial EOF is an error.
pub fn read_frame(reader: &mut impl Read) -> Result<Option<Frame>, String> {
    let mut size = [0_u8; 4];
    loop {
        match reader.read(&mut size[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("inference protocol header prefix: {e}")),
        }
    }
    read_exact_context(reader, &mut size[1..], "header prefix")?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 || size > MAX_HEADER_BYTES {
        return Err(format!(
            "inference protocol header length {size} is invalid"
        ));
    }
    let mut header_bytes = vec![0; size];
    read_exact_context(reader, &mut header_bytes, "header")?;
    let header: Value = serde_json::from_slice(&header_bytes)
        .map_err(|e| format!("inference protocol JSON: {e}"))?;
    if !header.is_object() || header["protocol"].as_u64() != Some(VERSION) {
        return Err("inference protocol version mismatch or invalid header".into());
    }
    let mut payload_size = [0; 4];
    read_exact_context(reader, &mut payload_size, "payload prefix")?;
    let payload_size = u32::from_le_bytes(payload_size) as usize;
    if payload_size > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "inference protocol payload length {payload_size} exceeds limit"
        ));
    }
    let mut payload = vec![0; payload_size];
    read_exact_context(reader, &mut payload, "payload")?;
    Ok(Some(Frame { header, payload }))
}

pub fn write_frame(writer: &mut impl Write, frame: &Frame) -> Result<(), String> {
    if !frame.header.is_object() || frame.header["protocol"].as_u64() != Some(VERSION) {
        return Err("inference protocol version mismatch or invalid header".into());
    }
    let header = serde_json::to_vec(&frame.header)
        .map_err(|e| format!("serialize inference header: {e}"))?;
    if header.is_empty()
        || header.len() > MAX_HEADER_BYTES
        || frame.payload.len() > MAX_PAYLOAD_BYTES
    {
        return Err("inference frame exceeds its bounded header/payload limits".into());
    }
    writer
        .write_all(&(header.len() as u32).to_le_bytes())
        .and_then(|()| writer.write_all(&header))
        .and_then(|()| writer.write_all(&(frame.payload.len() as u32).to_le_bytes()))
        .and_then(|()| writer.write_all(&frame.payload))
        .and_then(|()| writer.flush())
        .map_err(|e| format!("write inference frame: {e}"))
}

pub fn encode_audio(samples: &[f32]) -> Result<Vec<u8>, String> {
    if samples.len() > MAX_AUDIO_SAMPLES || samples.iter().any(|x| !x.is_finite()) {
        return Err("audio chunk is oversized or contains nonfinite samples".into());
    }
    let mut result = Vec::with_capacity(samples.len() * 4);
    for sample in samples {
        result.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(result)
}

pub fn decode_audio(payload: &[u8], sample_count: usize) -> Result<Vec<f32>, String> {
    if sample_count > MAX_AUDIO_SAMPLES || sample_count.checked_mul(4) != Some(payload.len()) {
        return Err("audio sample count does not match the bounded payload".into());
    }
    let mut result = Vec::with_capacity(sample_count);
    for bytes in payload.as_chunks::<4>().0 {
        let sample = f32::from_le_bytes(*bytes);
        if !sample.is_finite() {
            return Err("audio contains nonfinite samples".into());
        }
        result.push(sample);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn round_trip_and_reject_partial_or_oversized_frames() {
        let frame = Frame {
            header: json!({"protocol":1,"kind":"Recognize"}),
            payload: encode_audio(&[0.0, -0.5, 1.0]).unwrap(),
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &frame).unwrap();
        assert_eq!(read_frame(&mut Cursor::new(&bytes)).unwrap(), Some(frame));
        for end in 1..bytes.len() {
            assert!(read_frame(&mut Cursor::new(&bytes[..end])).is_err());
        }
        assert!(
            read_frame(&mut Cursor::new(Vec::<u8>::new()))
                .unwrap()
                .is_none()
        );
        assert!(read_frame(&mut Cursor::new(u32::MAX.to_le_bytes())).is_err());
    }

    #[test]
    fn audio_rejects_size_overflow_and_nonfinite_numbers() {
        assert!(encode_audio(&[f32::NAN]).is_err());
        assert!(decode_audio(&[0; 4], usize::MAX).is_err());
        assert!(decode_audio(&f32::INFINITY.to_le_bytes(), 1).is_err());
        assert_eq!(
            decode_audio(&encode_audio(&[-0.5, 0.25]).unwrap(), 2).unwrap(),
            vec![-0.5, 0.25]
        );
    }
}
