//! `TextEncoder` / `TextDecoder` (phase 5 M4 design 8.2): UTF-8 only, with the
//! `fatal` and `ignoreBOM` options the WebAPI takes.

use super::WebApiError;

/// The codes point values a UTF-8 label may be written as, once the label is
/// trimmed and lower-cased (design 8.2).
const UTF8_LABELS: [&str; 6] = [
    "utf-8",
    "utf8",
    "unicode-1-1-utf-8",
    "unicode11utf8",
    "unicode20utf8",
    "x-unicode20utf8",
];

/// `TextEncoder`: UTF-8 and nothing else.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextEncoder;

/// The options `TextDecoder` takes (design 8.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextDecoderOptions {
    /// Whether an invalid sequence is an error instead of U+FFFD.
    pub fatal: bool,
    /// Whether a leading BOM is kept as U+FEFF instead of being dropped.
    pub ignore_bom: bool,
}

/// `TextDecoder` (design 8.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextDecoder {
    fatal: bool,
    ignore_bom: bool,
}

impl TextEncoder {
    /// A UTF-8 encoder.
    pub fn new() -> Self {
        TextEncoder
    }

    /// The encoding this encoder writes.
    pub fn encoding(&self) -> &'static str {
        "utf-8"
    }

    /// The UTF-8 bytes of `input`.
    pub fn encode(&self, input: &str) -> Vec<u8> {
        input.as_bytes().to_vec()
    }
}

impl TextDecoder {
    /// A decoder for `label` (UTF-8 when it is `None`), or a `RangeError` for
    /// any label outside the UTF-8 family.
    pub fn new(label: Option<&str>, options: TextDecoderOptions) -> Result<Self, WebApiError> {
        let label = label.unwrap_or("utf-8");
        let normalized = label
            .trim_matches(|c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' '))
            .to_ascii_lowercase();
        if !UTF8_LABELS.contains(&normalized.as_str()) {
            return Err(WebApiError::Range("unsupported encoding label".to_string()));
        }
        Ok(TextDecoder {
            fatal: options.fatal,
            ignore_bom: options.ignore_bom,
        })
    }

    /// The encoding this decoder reads.
    pub fn encoding(&self) -> &'static str {
        "utf-8"
    }

    /// Whether an invalid sequence is an error.
    pub fn fatal(&self) -> bool {
        self.fatal
    }

    /// Whether a leading BOM is kept.
    pub fn ignore_bom(&self) -> bool {
        self.ignore_bom
    }

    /// The text of `input`, BOM and invalid sequences handled per the options.
    pub fn decode(&self, input: &[u8]) -> Result<String, WebApiError> {
        // One leading BOM is dropped by default; the WebAPI keeps it only when
        // the caller asked for `ignoreBOM`.
        let bytes = if self.ignore_bom {
            input
        } else {
            input
                .strip_prefix(&[0xEFu8, 0xBB, 0xBF][..])
                .unwrap_or(input)
        };
        if self.fatal {
            std::str::from_utf8(bytes)
                .map(str::to_string)
                .map_err(|_| WebApiError::Type("invalid UTF-8 sequence".to_string()))
        } else {
            Ok(String::from_utf8_lossy(bytes).into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_encoder_encodes_utf8_bytes() {
        let encoder = TextEncoder::new();
        assert_eq!(encoder.encoding(), "utf-8");
        assert_eq!(encoder.encode(""), Vec::<u8>::new());
        assert_eq!(encoder.encode("abc"), b"abc".to_vec());
        assert_eq!(encoder.encode("é😀"), "é😀".as_bytes().to_vec());
        assert_eq!(TextEncoder.encode("a"), vec![b'a']);
    }

    #[test]
    fn text_decoder_accepts_six_utf8_labels_and_rejects_others() {
        for label in [
            "utf-8",
            "UTF-8",
            " utf8 ",
            "\tunicode-1-1-utf-8\n",
            "unicode11utf8",
            "unicode20utf8",
            "x-unicode20utf8",
            "X-Unicode20Utf8",
        ] {
            let decoder = TextDecoder::new(Some(label), TextDecoderOptions::default())
                .unwrap_or_else(|error| panic!("{label:?}: {error}"));
            assert_eq!(decoder.encoding(), "utf-8");
        }
        let default = TextDecoder::new(None, TextDecoderOptions::default()).expect("no label");
        assert_eq!(default.encoding(), "utf-8");
        assert!(!default.fatal());
        assert!(!default.ignore_bom());

        for label in ["latin1", "utf-16", "iso-8859-1", "", "utf 8", "utf-8x"] {
            match TextDecoder::new(Some(label), TextDecoderOptions::default()) {
                Err(WebApiError::Range(message)) => {
                    assert_eq!(message, "unsupported encoding label", "{label:?}");
                }
                other => panic!("{label:?} was not rejected: {other:?}"),
            }
        }
    }

    #[test]
    fn text_decoder_bom_handling_default_vs_ignore_bom() {
        let bom = b"\xEF\xBB\xBFhello";
        let default = TextDecoder::new(None, TextDecoderOptions::default()).expect("decoder");
        assert_eq!(default.decode(bom), Ok("hello".to_string()));
        let keeping = TextDecoder::new(
            None,
            TextDecoderOptions {
                fatal: false,
                ignore_bom: true,
            },
        )
        .expect("decoder");
        assert!(keeping.ignore_bom());
        assert_eq!(keeping.decode(bom), Ok("\u{FEFF}hello".to_string()));

        // One BOM is dropped, a second one is text; one in the middle stays.
        let twice = b"\xEF\xBB\xBF\xEF\xBB\xBFx";
        assert_eq!(default.decode(twice), Ok("\u{FEFF}x".to_string()));
        assert_eq!(
            default.decode(b"a\xEF\xBB\xBFb"),
            Ok("a\u{FEFF}b".to_string())
        );
        assert_eq!(default.decode(b""), Ok(String::new()));
    }

    #[test]
    fn text_decoder_fatal_error_vs_replacement_character() {
        let invalid = b"a\xFFb";
        let fatal = TextDecoder::new(
            None,
            TextDecoderOptions {
                fatal: true,
                ignore_bom: false,
            },
        )
        .expect("decoder");
        assert!(fatal.fatal());
        match fatal.decode(invalid) {
            Err(WebApiError::Type(message)) => assert_eq!(message, "invalid UTF-8 sequence"),
            other => panic!("{other:?}"),
        }
        let lossy = TextDecoder::new(None, TextDecoderOptions::default()).expect("decoder");
        assert_eq!(lossy.decode(invalid), Ok("a\u{FFFD}b".to_string()));
        // A truncated sequence at the end is one replacement character.
        assert_eq!(lossy.decode(b"ab\xE2\x82"), Ok("ab\u{FFFD}".to_string()));
    }
}
