//! Acceptance 2 (rev 2.3, O-18): .NET StreamReader rules. A BOM selects UTF-8, UTF-16 LE/BE, or
//! UTF-32; otherwise UTF-8 with invalid bytes left for U+FFFD decoding; Windows-1252 only when
//! the type asks for it (Sigcheck), and a BOM still wins then.

mod common;
use common::*;
use timeline_reviewer_core::MessageLevel;
use timeline_reviewer_ingest::encoding::{Encoding, detect};
use timeline_reviewer_ingest::{OpenOptions, Origin, open};

const TEXT: &str = "Name,Note\nCaf\u{e9},na\u{ef}ve \u{2603}\nplain,two\n";

fn utf16(s: &str, le: bool, bom: bool) -> Vec<u8> {
    let mut v = Vec::new();
    if bom {
        v.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
    }
    for u in s.encode_utf16() {
        v.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
    }
    v
}

fn utf32(s: &str, le: bool) -> Vec<u8> {
    let mut v: Vec<u8> = if le {
        vec![0xFF, 0xFE, 0, 0]
    } else {
        vec![0, 0, 0xFE, 0xFF]
    };
    for ch in s.chars() {
        v.extend_from_slice(&if le {
            (ch as u32).to_le_bytes()
        } else {
            (ch as u32).to_be_bytes()
        });
    }
    v
}

fn warnings(o: &timeline_reviewer_ingest::Opened) -> Vec<&str> {
    o.messages
        .iter()
        .filter(|m| m.level == MessageLevel::Warning)
        .map(|m| m.text.as_str())
        .collect()
}

#[test]
fn utf8_without_bom() {
    let c = cache();
    let p = write(c.path(), "u8.csv", TEXT.as_bytes());
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!((o.encoding, o.origin), (Encoding::Utf8, Origin::Local));
    assert_eq!(field(&o, 1, 0), "Caf\u{e9}");
    assert!(warnings(&o).is_empty());
}

#[test]
fn utf8_bom() {
    let c = cache();
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(TEXT.as_bytes());
    let p = write(c.path(), "u8bom.csv", &b);
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.encoding, Encoding::Utf8Bom);
    assert_eq!(o.header, ["Name", "Note"]); // no U+FEFF on the first name
    assert_eq!(field(&o, 1, 1), "na\u{ef}ve \u{2603}");
    assert!(warnings(&o).is_empty());
}

#[test]
fn utf16_le_and_be_bom() {
    let c = cache();
    for (le, enc) in [(true, Encoding::Utf16Le), (false, Encoding::Utf16Be)] {
        let p = write(c.path(), "u16.csv", &utf16(TEXT, le, true));
        let o = open_in(&p, c.path()).unwrap();
        assert_eq!((o.encoding, o.origin), (enc, Origin::Transcoded));
        assert_eq!(o.header, ["Name", "Note"]);
        assert_eq!(o.index.len(), 2);
        assert_eq!(field(&o, 1, 0), "Caf\u{e9}");
        assert_eq!(field(&o, 1, 1), "na\u{ef}ve \u{2603}");
        assert!(warnings(&o).is_empty(), "{:?}", warnings(&o));
        // The transcode is a cache file the Opened value owns.
        let w = o.working.clone();
        assert!(w.starts_with(c.path()) && w.exists());
        drop(o);
        assert!(!w.exists(), "temp file removed on drop");
    }
}

#[test]
fn utf32_bom() {
    let c = cache();
    for (le, enc) in [(true, Encoding::Utf32Le), (false, Encoding::Utf32Be)] {
        let p = write(c.path(), "u32.csv", &utf32(TEXT, le));
        let o = open_in(&p, c.path()).unwrap();
        assert_eq!(o.encoding, enc);
        assert_eq!(field(&o, 1, 0), "Caf\u{e9}");
    }
}

#[test]
fn invalid_utf8_without_bom_stays_utf8_and_indexes_in_place() {
    let c = cache();
    // 0xE9 alone is not valid UTF-8. No fallback: the file is UTF-8, no warning, no transcode.
    let p = write(c.path(), "w.csv", b"Name,Note\nCaf\xe9,x\ny,\xff\xfe\n");
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!((o.encoding, o.origin), (Encoding::Utf8, Origin::Local));
    assert_eq!(o.index.len(), 2);
    assert!(warnings(&o).is_empty());
    // The bytes are untouched; decoding them lossily gives U+FFFD (the page builder's job).
    assert_eq!(
        String::from_utf8_lossy(&o.record(1).unwrap()),
        "Caf\u{fffd},x\n"
    );
}

#[test]
fn windows_1252_only_when_the_type_asks() {
    let c = cache();
    // 0xE9 = e-acute, 0x93/0x94 = curly quotes, 0x80 = euro.
    let p = write(c.path(), "sig.csv", b"Name,Note\nCaf\xe9,\x93q\x94 \x80\n");
    let mut opts = OpenOptions::new(c.path());
    opts.default_encoding = Encoding::Windows1252;
    let o = open(&p, &opts).unwrap();
    assert_eq!(
        (o.encoding, o.origin),
        (Encoding::Windows1252, Origin::Transcoded)
    );
    assert_eq!(field(&o, 1, 0), "Caf\u{e9}");
    assert_eq!(field(&o, 1, 1), "\u{201c}q\u{201d} \u{20ac}");
    assert!(warnings(&o).is_empty());
    // A BOM beats the type's encoding, as StreamReader does.
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(TEXT.as_bytes());
    let p = write(c.path(), "sigbom.csv", &b);
    let o = open(&p, &opts).unwrap();
    assert_eq!(o.encoding, Encoding::Utf8Bom);
    assert_eq!(field(&o, 1, 0), "Caf\u{e9}");
}

#[test]
fn detect_table() {
    let u8d = Encoding::Utf8;
    assert_eq!(detect(b"plain", u8d), Encoding::Utf8);
    assert_eq!(detect(b"", u8d), Encoding::Utf8);
    assert_eq!(detect(&[0xEF, 0xBB, 0xBF, b'a'], u8d), Encoding::Utf8Bom);
    assert_eq!(detect(&[0xFF, 0xFE, b'a', 0], u8d), Encoding::Utf16Le);
    assert_eq!(detect(&[0xFE, 0xFF, 0, b'a'], u8d), Encoding::Utf16Be);
    assert_eq!(detect(&[0xFF, 0xFE, 0, 0], u8d), Encoding::Utf32Le);
    assert_eq!(detect(&[0, 0, 0xFE, 0xFF], u8d), Encoding::Utf32Be);
    assert_eq!(detect(b"ab\xffcd", u8d), Encoding::Utf8);
    assert_eq!(
        detect(b"ab\xffcd", Encoding::Windows1252),
        Encoding::Windows1252
    );
    assert_eq!(
        detect(&[0xFF, 0xFE, b'a', 0], Encoding::Windows1252),
        Encoding::Utf16Le
    );
}
