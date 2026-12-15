use super::*;

#[test]
fn blocks_keep_owned_data_and_stop_on_failure() {
    let data = vec![2; DATA_BLOCK];
    let ptr = data.as_ptr();
    blocks(data, |block| { assert_eq!(block.as_ptr(), ptr); Ok(()) }).unwrap();
    let mut count = 0;
    let result = blocks(vec![1; DATA_BLOCK * 3 + 1], |_| {
        count += 1;
        if count == 2 { return Err(io::ErrorKind::BrokenPipe.into()); }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(count, 2);
    for n in [0, 3, 4, 5] { assert_eq!(status(&vec![0; n]).is_ok(), n == 4); }
}
