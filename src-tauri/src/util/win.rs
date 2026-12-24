//! Small Win32 string helpers shared by Shell / COM / path code.

use windows::core::PCWSTR;

/// UTF-16, nul-terminated buffer for passing to Win32 APIs.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Borrow a wide buffer as `PCWSTR` (buffer must outlive the call).
pub fn as_pcwstr(buf: &[u16]) -> PCWSTR {
    PCWSTR::from_raw(buf.as_ptr())
}

/// Reads a nul-terminated UTF-16 buffer produced by a Win32 API.
pub fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_roundtrip() {
        let w = to_wide("开发工具");
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(wide_to_string(&w), "开发工具");
    }
}
