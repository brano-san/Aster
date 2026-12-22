use super::layout_char;

const KEYS: &str = "1234567890-=QWERTYUIOP[]ASDFGHJKL;'ZXCVBNM,./";

fn check(name: &str, symbols: &str, expected: &str) {
    assert_eq!(symbols.chars().count(), KEYS.len(), "{name}");
    let mapped: String = KEYS.chars().zip(symbols.chars()).filter_map(|(key, symbol)| layout_char(Some(key), Some(symbol))).collect();
    assert_eq!(mapped, expected, "{name}");
}

#[test]
fn non_latin_layouts_keep_the_us_positions() {
    for (name, symbols) in [
        ("russian", "1234567890-=йцукенгшщзхъфывапролджэячсмитьбю."),
        ("hebrew", "1234567890-=/'קראטוןםפ][שדגכעיחלךף,זסבהנמצתץ."),
        ("greek", "1234567890-=;ςερτυθιοπ[]ασδφγηξκλ΄'ζχψωβνμ,./"),
    ] {
        check(name, symbols, KEYS);
    }
}

#[test]
fn latin_layouts_follow_their_letters() {
    check("dvorak", "1234567890[]',.pyfgcrl/=aoeuidhtns-;qjkxbmwvz", "1234567890[]',.PYFGCRL/=AOEUIDHTNS-;QJKXBMWVZ");
    check("azerty", "&é\"'(-è_çà)=azertyuiop^$qsdfghjklmùwxcvbn,;:!", "1234567890-=AZERTYUIOP[]QSDFGHJKLM'WXCVBN,,./");
    check("qwertz", "1234567890ß´qwertzuiopü+asdfghjklöäyxcvbnm,.-", "1234567890-=QWERTZUIOP[]ASDFGHJKL;'YXCVBNM,.-");
    check("colemak", "1234567890-=qwfpgjluy;[]arstdhneio'zxcvbkm,./", "1234567890-=QWFPGJLUY;[]ARSTDHNEIO'ZXCVBKM,./");
}

#[test]
fn keys_without_a_usable_symbol_fall_back_to_the_position() {
    assert_eq!(layout_char(Some('C'), None), Some('C'));
    assert_eq!(layout_char(None, Some('c')), Some('C'));
    assert_eq!(layout_char(None, Some('<')), None);
}
