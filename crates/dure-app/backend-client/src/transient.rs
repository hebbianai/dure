//! Buffers owned by the two ends of a single-request connection.
use serde_json::Value;

/// A request's body that may hold a value: zeroed when it goes, also when
/// the request is cancelled.
pub struct Wiped(pub Value, bool);
impl Wiped {
    pub fn new(value: Value) -> Self {
        Self(value, true)
    }
    pub fn request(operation: &str, value: Value) -> Self {
        Self(value, crate::served_alone(operation))
    }
    pub fn take(&mut self) -> Value {
        self.0.take()
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        if self.1 {
            wipe_json(&mut self.0);
        }
    }
}

/// Zeroes bytes that may have held a value, in a way the compiler keeps.
pub fn wipe_bytes(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: `byte` is a valid, aligned reference this owns alone.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Zeroes every string of a request or an answer that may have held a
/// value. Zero bytes are still UTF-8, so each stays a string.
fn wipe_json(value: &mut Value) {
    match value {
        Value::String(text) => {
            // SAFETY: only zero bytes are written, which are valid UTF-8.
            wipe_bytes(unsafe { text.as_bytes_mut() });
        }
        Value::Array(items) => items.iter_mut().for_each(wipe_json),
        Value::Object(fields) => fields.values_mut().for_each(wipe_json),
        _ => {}
    }
}

pub struct WipedBytes(pub Vec<u8>);

impl Drop for WipedBytes {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

impl WipedBytes {
    pub fn encode(value: &impl serde::Serialize, capacity: usize) -> serde_json::Result<Self> {
        let mut frame = Self(vec![0; capacity]);
        let mut writer = std::io::Cursor::new(frame.0.as_mut_slice());
        serde_json::to_writer(&mut writer, value)?;
        let used = writer.position() as usize;
        frame.0.truncate(used);
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clears_nested_text_and_bounds_the_frame() {
        let mut body = serde_json::json!({"nested":[{"value":"sample"}]});
        let frame = WipedBytes::encode(&body, 128).unwrap();
        assert!(serde_json::from_slice::<Value>(&frame.0).unwrap() == body);
        assert!(WipedBytes::encode(&body, frame.0.len() - 1).is_err());
        wipe_json(&mut body);
        assert!(
            body["nested"][0]["value"]
                .as_str()
                .unwrap()
                .bytes()
                .all(|b| b == 0)
        );
    }
}
