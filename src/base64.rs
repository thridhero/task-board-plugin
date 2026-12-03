//! Base64, for the screenshots pasted into a task.
//!
//! The pages talk JSON only, so an image crosses the bridge as a `data:` URL.
//! A dozen lines of the standard alphabet beat a dependency here, and they are
//! easier to audit than a crate for the one thing this plugin needs.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The base64 of `bytes`, with `=` padding.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let value = (first << 16) | (second << 8) | third;
        out.push(ALPHABET[((value >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((value >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[((value >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(value & 63) as usize] as char } else { '=' });
    }
    out
}

/// The bytes of `text`, or `None` when it is not base64: no stray characters,
/// no data after the padding, no leftover bits.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len().div_ceil(4) * 3);
    let mut accumulator = 0u32;
    let mut bits = 0u32;
    let mut data_chars = 0usize;
    let mut padding = 0usize;
    for byte in text.trim().bytes() {
        match byte {
            b'\n' | b'\r' | b' ' | b'\t' => continue,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => {}
        }
        if padding > 0 {
            return None;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        accumulator = (accumulator << 6) | value as u32;
        bits += 6;
        data_chars += 1;
        if bits >= 8 {
            bits -= 8;
            out.push(((accumulator >> bits) & 0xff) as u8);
            accumulator &= (1u32 << bits) - 1;
        }
    }
    // A final group of two or three characters may stand for one or two bytes;
    // a single character, or padding that does not complete the group, cannot.
    match (data_chars % 4, padding) {
        (0, 0) | (2, 0) | (2, 2) | (3, 0) | (3, 1) => Some(out),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rfc_vectors_round_trip() {
        let vectors = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (text, encoded) in vectors {
            assert_eq!(encode(text.as_bytes()), encoded, "{text:?}");
            assert_eq!(decode(encoded).as_deref(), Some(text.as_bytes()), "{text:?}");
        }
    }

    #[test]
    fn a_binary_payload_round_trips() {
        let png = [0x89u8, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff, 0x7f, 0x10];
        let encoded = encode(&png);
        assert_eq!(decode(&encoded).as_deref(), Some(&png[..]));
    }

    #[test]
    fn junk_is_not_decoded_silently() {
        assert_eq!(decode("Zm9v!"), None, "a stray character is refused");
        assert_eq!(decode("Zg==Zg=="), None, "data after the padding is refused");
        assert_eq!(decode("Zg="), None, "a shortened final group is refused");
    }
}
