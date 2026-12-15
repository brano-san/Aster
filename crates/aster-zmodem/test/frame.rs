use super::*;

fn stream(wide: bool) -> (Vec<u8>, Vec<Item>) {
    let header = Header::at(ZDATA, 42);
    let mut bytes = bin_header(header, wide);
    let mut expected = vec![Item::Header(header)];
    for end in [ZCRCG, ZCRCQ, ZCRCE] {
        let data: Vec<u8> = (0..=255).collect();
        bytes.extend(subpacket(&data, end, wide));
        expected.push(Item::Subpacket { data, end });
    }
    (bytes, expected)
}

#[test]
fn the_initial_hex_header_matches_the_wire_example() {
    assert_eq!(hex_header(Header::new(ZRQINIT, [0; 4])), b"**\x18B00000000000000\r\x8a\x11");
}

#[test]
fn all_special_bytes_are_escaped() {
    let data = [0x0d, 0x10, 0x11, 0x13, 0x18, 0x8d, 0x90, 0x91, 0x93];
    let mut out = Vec::new();
    escape(&data, &mut out);
    assert_eq!(out, data.into_iter().flat_map(|b| [ZDLE, b ^ 0x40]).collect::<Vec<_>>());
    escape(b"a", &mut out);
    assert_eq!(out.last(), Some(&b'a'));
}

#[test]
fn hex_headers_preserve_flags() {
    let h = Header::new(ZRINIT, [0, 0, 0, CANFDX | CANOVIO | CANFC32]);
    assert_eq!(Decoder::new().feed(&hex_header(h)), vec![Item::Header(h)]);
    assert_eq!(h.flags(), CANFDX | CANOVIO | CANFC32);
}

#[test]
fn binary_headers_support_crc16() {
    let h = Header::at(ZRPOS, 0x1813100d);
    assert_eq!(Decoder::new().feed(&bin_header(h, false)), vec![Item::Header(h)]);
}

#[test]
fn binary_headers_support_crc32() {
    let h = Header::at(ZRPOS, 0x9391908d);
    assert_eq!(Decoder::new().feed(&bin_header(h, true)), vec![Item::Header(h)]);
}

#[test]
fn positions_are_little_endian() {
    let h = Header::at(ZRPOS, 0x01020304);
    assert_eq!(h.data, [4, 3, 2, 1]);
    assert_eq!(h.position(), 0x01020304);
}

#[test]
fn consecutive_subpackets_preserve_every_byte_with_crc16() {
    let (bytes, expected) = stream(false);
    assert_eq!(Decoder::new().feed(&bytes), expected);
}

#[test]
fn consecutive_subpackets_preserve_every_byte_with_crc32() {
    let (bytes, expected) = stream(true);
    assert_eq!(Decoder::new().feed(&bytes), expected);
}

#[test]
fn every_byte_boundary_can_split_the_stream() {
    for wide in [false, true] {
        let (bytes, expected) = stream(wide);
        let mut decoder = Decoder::new();
        let actual: Vec<_> = bytes.chunks(1).flat_map(|c| decoder.feed(c)).collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn corrupted_data_is_rejected_and_a_new_header_recovers() {
    let h = Header::at(ZDATA, 0);
    let mut bytes = bin_header(h, true);
    let mut packet = subpacket(b"hello", ZCRCE, true);
    packet[2] ^= 1;
    bytes.extend(packet);
    bytes.extend(hex_header(Header::at(ZRPOS, 0)));
    assert_eq!(Decoder::new().feed(&bytes), vec![Item::Header(h), Item::BadCrc, Item::Header(Header::at(ZRPOS, 0))]);
}

#[test]
fn corrupted_hex_headers_are_rejected() {
    for byte in *b"1z" {
        let mut bytes = hex_header(Header::new(ZRQINIT, [0; 4]));
        bytes[5] = byte;
        assert_eq!(Decoder::new().feed(&bytes), vec![Item::BadCrc]);
    }
}

#[test]
fn shell_text_and_flow_control_before_headers_are_ignored() {
    let mut bytes = b"hello\r\n\x11\x13***oops".to_vec();
    let h = Header::at(ZACK, 123);
    bytes.extend(hex_header(h));
    assert_eq!(Decoder::new().feed(&bytes), vec![Item::Header(h)]);
}

#[test]
fn five_cancel_bytes_work_across_chunks() {
    let mut decoder = Decoder::new();
    assert!(decoder.feed(&[CAN; 4]).is_empty());
    assert_eq!(decoder.feed(&[CAN]), vec![Item::Cancel]);
    let h = Header::at(ZACK, 1);
    assert_eq!(decoder.feed(&hex_header(h)), vec![Item::Header(h)]);
}

#[test]
fn four_cancel_bytes_do_not_cancel() {
    assert!(Decoder::new().feed(&[CAN, CAN, CAN, CAN, b'a']).is_empty());
}

#[test]
fn flow_control_inside_a_subpacket_is_discarded() {
    let h = Header::at(ZDATA, 0);
    let mut bytes = bin_header(h, false);
    let mut packet = subpacket(b"abc", ZCRCE, false);
    packet.splice(1..1, [XON, XOFF, 0x91, 0x93]);
    bytes.extend(packet);
    assert_eq!(Decoder::new().feed(&bytes), vec![Item::Header(h), Item::Subpacket { data: b"abc".to_vec(), end: ZCRCE }]);
}

#[test]
fn detection_returns_the_earliest_direction() {
    assert_eq!(detect(b"text**\x18B00"), Some((4, Detected::Receive)));
    assert_eq!(detect(b"**\x18B01**\x18B00"), Some((0, Detected::Send)));
    assert_eq!(detect(b"nothing"), None);
}

#[test]
fn hex_data_headers_consume_their_tail_before_payload() {
    let h = Header::at(ZDATA, 0);
    let mut bytes = hex_header(h);
    bytes.extend(subpacket(b"\r\nhello", ZCRCW, false));
    let mut decoder = Decoder::new();
    let actual: Vec<_> = bytes.chunks(1).flat_map(|c| decoder.feed(c)).collect();
    assert_eq!(actual, vec![Item::Header(h), Item::Subpacket { data: b"\r\nhello".to_vec(), end: ZCRCW }]);
}

#[test]
fn oversized_subpackets_are_rejected() {
    let mut bytes = bin_header(Header::at(ZDATA, 0), false);
    bytes.extend(subpacket(&vec![b'a'; 8193], ZCRCE, false));
    assert!(Decoder::new().feed(&bytes).contains(&Item::BadCrc));
}

#[test]
fn invalid_escape_pairs_are_rejected() {
    let mut bytes = bin_header(Header::at(ZDATA, 0), false);
    bytes.extend([ZDLE, b'?']);
    assert_eq!(Decoder::new().feed(&bytes).last(), Some(&Item::BadCrc));
}

#[test]
fn rubout_escapes_are_accepted() {
    let h = Header::at(ZDATA, 0);
    let mut bytes = bin_header(h, false);
    let packet = subpacket(&[0x7f, 0xff], ZCRCE, false);
    bytes.extend([ZDLE, ZRUB0, ZDLE, ZRUB1]);
    bytes.extend(&packet[2..]);
    assert_eq!(Decoder::new().feed(&bytes), vec![Item::Header(h), Item::Subpacket { data: vec![0x7f, 0xff], end: ZCRCE }]);
}

#[test]
fn counted_items_report_how_far_the_input_was_read() {
    let fin = hex_header(Header::new(ZFIN, [0; 4]));
    let mut bytes = b"$ ".to_vec();
    bytes.extend(&fin);
    bytes.extend(b"OO");
    bytes.extend([CAN; 5]);
    bytes.extend(b"tail");
    let header_end = 2 + fin.len() - 2;
    let cancel_end = 2 + fin.len() + 2 + 5;
    assert_eq!(Decoder::new().feed_counted(&bytes), vec![(header_end, Item::Header(Header::new(ZFIN, [0; 4]))), (cancel_end, Item::Cancel)]);
}

#[test]
fn detection_finds_starts_on_every_offset_across_scan_blocks() {
    let reference = |bytes: &[u8]| bytes.windows(6).enumerate().find_map(|(i, w)| match w {
        b"**\x18B00" => Some((i, Detected::Receive)),
        b"**\x18B01" => Some((i, Detected::Send)),
        _ => None,
    });
    for at in 0..200 {
        for tail in [b"**\x18B00".as_slice(), b"**\x18B01", b"**\x18B0", b"*\x18B00", b"***\x18B01"] {
            let mut bytes = vec![b'*'; at / 3];
            bytes.resize(at, b'x');
            bytes.extend_from_slice(tail);
            bytes.extend_from_slice(b"rest*");
            assert_eq!(detect(&bytes), reference(&bytes), "{at} {tail:?}");
            assert_eq!(detect(&bytes[..at + tail.len() - 1]), reference(&bytes[..at + tail.len() - 1]));
        }
    }
}

#[test]
fn ordinary_blocks_are_borrowed_during_detection() {
    let mut detector = Detector::default();
    let block = vec![b'x'; 65536];
    let mut borrowed = 0;
    for _ in 0..1024 {
        assert!(detector.feed(&block, |text| {
            assert_eq!(text.as_ptr(), block.as_ptr());
            borrowed += text.len();
        }).is_none());
    }
    println!("borrowed={borrowed}");
    assert_eq!(borrowed, 64 * 1024 * 1024);
    assert!(detector.flush().is_empty());
}

#[test]
fn borrowed_scan_distinguishes_saved_text_from_the_current_block() {
    for (offer, kind) in [(b"**\x18B00", Detected::Receive), (b"**\x18B01", Detected::Send)] {
        for split in 0..offer.len() {
            let mut detector = Detector::default();
            let first = detector.scan(&offer[..split]);
            assert!(first.text.is_empty() && first.prefix.is_empty() && first.offer.is_none());
            assert_eq!(detector.pending_len(), split);
            let rest = detector.scan(&offer[split..]);
            assert_eq!(rest.offer, Some((kind, offer.to_vec())));
            assert_eq!(detector.pending_len(), 0);
            detector.scan(&offer[..split]);
            let next = b"ignored**";
            let plain = detector.scan(next);
            assert_eq!(plain.prefix, &offer[..split]);
            assert_eq!(plain.text.as_ptr(), next.as_ptr());
            assert_eq!(plain.text, b"ignored");
            assert_eq!(detector.pending_len(), 2);
            assert_eq!(detector.flush(), b"**");
            assert!(detector.flush().is_empty());
        }
    }
}

#[test]
fn initial_offer_survives_every_read_split() {
    for (offer, kind) in [(b"**\x18B00", Detected::Receive), (b"**\x18B01", Detected::Send)] {
        for at in 1..6 {
            let mut detector = Detector::default();
            let mut text = Vec::new();
            assert!(detector.feed(&offer[..at], |_| panic!()).is_none());
            let mut tail = offer[at..].to_vec();
            tail.extend_from_slice(b"tail");
            let (detected, bytes) = detector.feed(&tail, |s| text.extend_from_slice(s)).unwrap();
            assert!(text.is_empty());
            assert_eq!(detected, kind);
            assert_eq!(bytes, [offer.as_slice(), b"tail"].concat());
            assert!(detector.flush().is_empty());
        }
        let mut detector = Detector::default();
        let mut text = Vec::new();
        for &byte in b"head***\x18B0" {
            assert!(detector.feed(&[byte], |s| text.extend_from_slice(s)).is_none());
        }
        assert_eq!(detector.feed(&offer[5..], |_| panic!()), Some((kind, offer.to_vec())));
        assert_eq!(text, b"head*");
    }
}

#[test]
fn false_offer_and_eof_return_text_exactly_once() {
    for input in [b"prompt*".as_slice(), b"**\x18B0", b"**\x18B2**x****", b"", b"a**\x18B*\x18B00"] {
        for chunk in 1..=8 {
            let mut detector = Detector::default();
            let mut text = Vec::new();
            for bytes in input.chunks(chunk) {
                assert!(detector.feed(bytes, |s| text.extend_from_slice(s)).is_none());
                assert!(detector.feed(&[], |_| panic!()).is_none());
            }
            text.extend_from_slice(detector.flush());
            assert_eq!(text, input);
            assert!(detector.flush().is_empty());
        }
    }
}

#[test]
fn subpacket_crc_covers_marker_once_at_every_chunk_size() {
    for wide in [false, true] {
        for data in [vec![], vec![ZDLE; 1024], (0..=255).cycle().take(8192).collect()] {
            for end in [ZCRCE, ZCRCG, ZCRCQ, ZCRCW] {
                let mut checked = data.clone();
                checked.push(end);
                let mut expected = Vec::new();
                escape(&data, &mut expected);
                expected.extend([ZDLE, end]);
                if wide {
                    escape(&crate::crc::crc32(&checked).to_le_bytes(), &mut expected);
                } else {
                    escape(&crate::crc::crc16(&checked).to_be_bytes(), &mut expected);
                }
                if end == ZCRCW { expected.push(XON); }
                assert_eq!(subpacket(&data, end, wide), expected);
                for size in [1, 17, 8192] {
                    let mut decoder = Decoder::new();
                    decoder.feed(&bin_header(Header::at(ZDATA, 0), wide));
                    let mut items = Vec::new();
                    for (i, chunk) in expected.chunks(size).enumerate() {
                        items.extend(decoder.feed_counted(chunk).into_iter().map(|(at, item)| (i * size + at, item)));
                    }
                    assert_eq!(items, [(expected.len() - usize::from(end == ZCRCW), Item::Subpacket { data: data.clone(), end })]);
                }
            }
        }
    }
}

#[test]
fn sender_and_receiver_repeat_the_same_abort_bytes() {
    let mut sender = crate::send::Sender::new(Vec::new());
    let mut receiver = crate::receive::Receiver::new();
    let expected = [0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 8, 8, 8, 8, 8, 8, 8, 8];
    for _ in 0..2 {
        assert_eq!(sender.abort(), expected);
        assert_eq!(receiver.abort(), expected);
        assert!(sender.finished() && receiver.finished());
    }
}
