use super::*;

#[test]
fn shell_commands_round_trip_wide_paths() {
    let exe = OsString::from_wide(&[67, 58, 92, 0xd812, 46, 101, 120, 101]);
    let command = quoted(Path::new(&exe), " url \"%1\"");
    let icon = quoted(Path::new(&exe), ",0");
    assert_eq!(command.encode_wide().nth(4), Some(0xd812));
    let values = [("", Value::text(&command)), ("Icon", Value::text(&icon)), ("Empty", Value::text(""))];
    for (_, value) in &values {
        let (_, bytes) = value.encode().unwrap();
        let words: Vec<_> = bytes.as_chunks::<2>().0.iter().map(|&word| u16::from_le_bytes(word)).collect();
        assert_eq!(words.last(), Some(&0));
        assert_eq!(&Value::Text(OsString::from_wide(&words[..words.len() - 1])), value);
    }
    assert!(Value::text("a\0b").encode().is_err());
}

#[test]
fn registry_text_retries_growth_and_distinguishes_empty_from_missing() {
    let value = query_text(|buffer, size| {
        let Some(units) = buffer else { *size = 2; return ERROR_SUCCESS };
        if *size == 2 {
            assert_eq!(units.len(), 1);
            *size = 6;
            return ERROR_MORE_DATA;
        }
        units.copy_from_slice(&[65, 0xd812, 0]);
        ERROR_SUCCESS
    }).unwrap();
    assert_eq!(value, Some(OsString::from_wide(&[65, 0xd812])));
    assert_eq!(query_text(|_, _| ERROR_FILE_NOT_FOUND).unwrap(), None);
    assert_eq!(query_text(|_, len| { *len = 2; ERROR_SUCCESS }).unwrap(), Some(OsString::new()));
    assert_eq!(query_text(|_, len| { *len = 3; ERROR_SUCCESS }).unwrap_err().kind(), io::ErrorKind::InvalidData);
}
