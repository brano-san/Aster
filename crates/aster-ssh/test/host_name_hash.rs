use super::*;

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

#[test]
fn codes_match_the_rfc_2202_vectors() {
    let vectors: [(&[u8], &[u8], &str); 7] = [
        (&[0x0b; 20], b"Hi There", "b617318655057264e28bc0b6fb378c8ef146be00"),
        (b"Jefe", b"what do ya want for nothing?", "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"),
        (&[0xaa; 20], &[0xdd; 50], "125d7342b9ac11cd91a39af48aa17b4f63f175d3"),
        (&bytes("0102030405060708090a0b0c0d0e0f10111213141516171819"), &[0xcd; 50], "4c9007f4026250c6bc8414f9bf50c86c2d7235da"),
        (&[0x0c; 20], b"Test With Truncation", "4c1a03424b55e07fe7f27be1d58bb9324a9a5a04"),
        (&[0xaa; 80], b"Test Using Larger Than Block-Size Key - Hash Key First", "aa4ae5e15272d00e95705637ce8a3b55ed402112"),
        (&[0xaa; 80], b"Test Using Larger Than Block-Size Key and Larger Than One Block-Size Data", "e8e99d0f45237d786d6bbaa7965c7808bbff1a91"),
    ];
    for (key, message, code) in vectors {
        let mut code = bytes(code);
        assert!(verify(key, message, &code));
        assert!(!verify(key, message, &code[..19]));
        code[19] ^= 1;
        assert!(!verify(key, message, &code));
    }
}

#[test]
fn only_a_well_formed_entry_of_the_same_name_matches() {
    let entry = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";
    assert_eq!(matches(entry, "example.com"), Some(true));
    assert_eq!(matches(entry, "example.org"), Some(false));
    assert_eq!(matches("|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=", "example.com"), None);
    assert_eq!(matches("example.com", "example.com"), None);
}
