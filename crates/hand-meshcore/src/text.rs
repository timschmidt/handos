//! Which texts are accepted from outside.

/// Longest text of a message in bytes. In a channel, the sender's name and two more bytes count as well.
pub const MAX_TEXT: usize = 160;

/// Text up to the first zero, if it is UTF-8 without control characters and only zeros follow, except for a retry
/// counter directly after the first one.
pub(crate) fn padded(data: &[u8]) -> Option<&str> {
    let len = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    let (text, padding) = data.split_at(len);
    let padding_ok = padding.iter().enumerate().all(|(i, b)| *b == 0 || i == 1 && *b >= 4 && *b != 0xFF);
    let text = core::str::from_utf8(text).ok()?;
    let clean = !text.bytes().any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'));
    (padding_ok && clean).then_some(text)
}

/// The part of a text that fits into so many bytes without cutting a character.
pub(crate) fn fit(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}
