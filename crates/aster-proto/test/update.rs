use super::*;

#[test]
fn update_codec_preserves_padding_and_rejects_noncanonical_bits() {
    for (bytes, encoded) in [(b"".as_slice(), ""), (b"A", "QQ=="), (b"AB", "QUI="), (b"ABC", "QUJD")] {
        assert_eq!(base64_encode(bytes), encoded);
        for text in [encoded, encoded.trim_end_matches('=')] {
            assert_eq!(base64_decode(&format!(" \n{text}\t")).unwrap(), bytes);
        }
    }
    for text in ["A", "QR==", "QUJ=", "QU=I", "QU I", "_w=="] {
        assert_eq!(base64_decode(text), None);
    }
}
