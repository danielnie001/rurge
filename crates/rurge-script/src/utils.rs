//! `$utils.ungzip`: a gzip stream taken apart, bounded (phase 5 M4 design 4.2).

use std::io::Read;

use flate2::read::MultiGzDecoder;

/// The most a decompressed body may be: 128 MiB, in MiB (design 4.2).
pub const UNGZIP_MAX: usize = 128 * 1024 * 1024;

/// `$utils.ungzip`: the decompressed bytes, or `None` on any failure — an
/// empty input, a bad header, a bad CRC, a truncated stream, or more than
/// `UNGZIP_MAX` bytes (design 4.2, the manual's "or null on failure").
pub fn ungzip(input: &[u8]) -> Option<Vec<u8>> {
    ungzip_limited(input, UNGZIP_MAX)
}

/// `ungzip` with the bound the caller states, so that the tests need not build
/// a 128 MiB body to stand on the edge (design 4.2). The decompression stops
/// as soon as the output passes `limit`, so a stream that would expand far
/// past it costs one byte over `limit` of memory, not the whole expansion.
pub(crate) fn ungzip_limited(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    if input.is_empty() {
        return None;
    }
    // The decoder stops being read once it has given one byte more than the
    // bound, so a stream that would expand to gigabytes costs the bound plus
    // the buffer, not the expansion (design 4.2).
    let mut decoder = MultiGzDecoder::new(input).take((limit as u64).saturating_add(1));
    let mut out = Vec::new();
    let mut buffer = [0u8; 8 * 1024];
    loop {
        match decoder.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                out.extend_from_slice(&buffer[..read]);
                if out.len() > limit {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    /// One gzip member holding `input`.
    fn gzip(input: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(input).expect("write the member");
        encoder.finish().expect("finish the member")
    }

    #[test]
    fn ungzip_single_member_roundtrip() {
        let body = b"hello rurge".to_vec();
        assert_eq!(ungzip(&gzip(&body)), Some(body));
        // A member that compressed nothing decompresses to nothing.
        assert_eq!(ungzip(&gzip(b"")), Some(Vec::new()));
    }

    #[test]
    fn ungzip_multi_member_concatenated_streams() {
        let mut both = gzip(b"first");
        both.extend_from_slice(&gzip(b"-second"));
        assert_eq!(ungzip(&both).as_deref(), Some(&b"first-second"[..]));
    }

    #[test]
    fn ungzip_rejects_empty_truncated_and_corrupt_input() {
        assert_eq!(ungzip(b""), None);
        let mut truncated = gzip(b"a truncated member");
        truncated.truncate(truncated.len() - 4);
        assert_eq!(ungzip(&truncated), None);
        let mut corrupt = gzip(b"a corrupt member");
        let crc = corrupt.len() - 8;
        corrupt[crc] ^= 0xff;
        assert_eq!(ungzip(&corrupt), None);
        assert_eq!(ungzip(b"not gzip at all"), None);
    }

    #[test]
    fn ungzip_limited_accepts_exact_limit_and_rejects_one_byte_over() {
        let exact = vec![0u8; 1024];
        assert_eq!(ungzip_limited(&gzip(&exact), 1024), Some(exact));
        let over = vec![0u8; 1025];
        assert_eq!(ungzip_limited(&gzip(&over), 1024), None);
    }

    #[test]
    fn ungzip_rejects_high_ratio_gzip_bomb_streaming() {
        // 2 MiB of zeros compress to a few KiB: the bound must stop the read
        // once the output passes it instead of expanding the whole member.
        let bomb = gzip(&vec![0u8; 2 * 1024 * 1024]);
        assert!(bomb.len() < 64 * 1024, "{} bytes", bomb.len());
        assert_eq!(ungzip_limited(&bomb, 64 * 1024), None);

        // The same through `ungzip`: 129 MiB of zeros, compressed in a stream
        // so that the test itself never holds more than a MiB of them.
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let block = vec![0u8; 1024 * 1024];
        for _ in 0..129 {
            encoder.write_all(&block).expect("write the block");
        }
        let big = encoder.finish().expect("finish the bomb");
        assert!(big.len() < 1024 * 1024, "{} bytes", big.len());
        assert_eq!(ungzip(&big), None);
        assert_eq!(UNGZIP_MAX, 128 * 1024 * 1024);
    }
}
