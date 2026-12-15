//! `atob` / `btoa` (phase 5 M4 design 8.1): standard Base64 with `=` padding,
//! and the WHATWG forgiving-base64 reader the browser's `atob` is.

use base64::Engine as _;
use base64::engine::general_purpose::{GeneralPurpose, STANDARD};

use super::WebApiError;

/// `btoa` over bytes: standard Base64 with `=` padding.
pub fn btoa_bytes(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// `btoa` over text: every code point must fit in one byte (latin1), else
/// `InvalidCharacterError` (design 8.1).
pub fn btoa_str(s: &str) -> Result<String, WebApiError> {
    let mut bytes = Vec::with_capacity(s.len());
    for c in s.chars() {
        let code = c as u32;
        if code > 0xFF {
            return Err(WebApiError::InvalidCharacter);
        }
        bytes.push(code as u8);
    }
    Ok(btoa_bytes(&bytes))
}

/// The forgiving reader of `atob` (design 8.1): the standard alphabet, padding
/// optional, and the unused trailing bits (the four or two bits a two- or
/// three-character tail leaves) ignored, as the browsers ignore them.
fn forgiving() -> GeneralPurpose {
    GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    )
}

/// Whether `byte` is one of the five ASCII characters a forgiving reader
/// drops.
fn is_forgiven_whitespace(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ')
}

/// Whether `byte` is in the standard Base64 alphabet.
fn is_standard_alphabet(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/')
}

/// `atob`: WHATWG forgiving-base64 (design 8.1).
pub fn atob(input: &str) -> Result<Vec<u8>, WebApiError> {
    // Every character outside ASCII fails the alphabet check below, so bytes
    // and code points come to the same answer here.
    let mut data: Vec<u8> = input
        .bytes()
        .filter(|byte| !is_forgiven_whitespace(*byte))
        .collect();
    if data.len() % 4 == 0 {
        // Padding may end a four-slot group, at most two of them.
        for _ in 0..2 {
            if data.last() == Some(&b'=') {
                data.pop();
            }
        }
    }
    if data.len() % 4 == 1 {
        return Err(WebApiError::InvalidCharacter);
    }
    // A `=` left after the trim was not at the end of a four-slot group, and a
    // byte outside the alphabet is not Base64 either.
    if !data.iter().all(|byte| is_standard_alphabet(*byte)) {
        return Err(WebApiError::InvalidCharacter);
    }
    forgiving()
        .decode(&data)
        .map_err(|_| WebApiError::InvalidCharacter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btoa_and_atob_ascii_and_latin1_roundtrip() {
        assert_eq!(btoa_bytes(b""), "");
        assert_eq!(btoa_bytes(b"f"), "Zg==");
        assert_eq!(btoa_bytes(b"fo"), "Zm8=");
        assert_eq!(btoa_bytes(b"foo"), "Zm9v");
        assert_eq!(btoa_bytes(b"foob"), "Zm9vYg==");
        assert_eq!(btoa_bytes(b"fooba"), "Zm9vYmE=");
        assert_eq!(btoa_bytes(b"foobar"), "Zm9vYmFy");

        // A code point up to U+00FF is one byte in the latin1 view `btoa` takes.
        assert_eq!(btoa_str("é"), Ok("6Q==".to_string()));
        assert_eq!(btoa_str("ÿ"), Ok("/w==".to_string()));
        assert_eq!(btoa_str(""), Ok(String::new()));
        assert_eq!(atob("6Q=="), Ok(vec![0xE9]));
        assert_eq!(atob("Zm9vYmFy"), Ok(b"foobar".to_vec()));
        assert_eq!(atob(""), Ok(Vec::new()));

        let every_byte: Vec<u8> = (0..=255u8).collect();
        assert_eq!(atob(&btoa_bytes(&every_byte)), Ok(every_byte));
    }

    #[test]
    fn atob_strips_whatwg_whitespace_and_handles_missing_padding() {
        // Tab, line feed, form feed, carriage return and space are dropped;
        // nothing else is.
        assert_eq!(atob(" Z m 9 v\tYmFy\n"), Ok(b"foobar".to_vec()));
        assert_eq!(atob("\r\nZg==\x0C "), Ok(b"f".to_vec()));
        // Padding may be left off when the input is not a multiple of four.
        assert_eq!(atob("Zg"), Ok(b"f".to_vec()));
        assert_eq!(atob("Zm8"), Ok(b"fo".to_vec()));
        assert_eq!(atob("Zm9vYg"), Ok(b"foob".to_vec()));
        assert_eq!(atob("Zm9vYmE"), Ok(b"fooba".to_vec()));
        // The forgiving reader lets the unused trailing bits be anything, as
        // the browsers do: "QR" holds one byte and four leftover bits.
        assert_eq!(atob("QR"), Ok(b"A".to_vec()));
    }

    #[test]
    fn atob_rejects_bad_length_and_invalid_characters() {
        assert_eq!(atob("Z"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9vY"), Err(WebApiError::InvalidCharacter));
        // `=` only ends a four-slot group, and is never stripped when the
        // length is not a multiple of four.
        assert_eq!(atob("Zg="), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm=v"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("===="), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9v!"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9v_"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9v-"), Err(WebApiError::InvalidCharacter));
        // A vertical tab and a no-break space are not the ASCII whitespace the
        // reader strips, so each is a character outside the alphabet.
        assert_eq!(atob("Zm8\x0B"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9v\u{00A0}"), Err(WebApiError::InvalidCharacter));
        assert_eq!(atob("Zm9vé"), Err(WebApiError::InvalidCharacter));
    }

    #[test]
    fn btoa_str_rejects_code_points_above_0xff() {
        assert_eq!(btoa_str("Ā"), Err(WebApiError::InvalidCharacter));
        assert_eq!(btoa_str("abc\u{10000}"), Err(WebApiError::InvalidCharacter));
        assert_eq!(btoa_str("😀"), Err(WebApiError::InvalidCharacter));
        // Right on the edge: U+00FF still fits, as the single byte 0xFF.
        assert_eq!(btoa_str("abcÿ"), Ok("YWJj/w==".to_string()));
    }
}
