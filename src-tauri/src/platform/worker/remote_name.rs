//! Names on a server. They are bytes there, though nearly always UTF-8.
//!
//! A name that cannot be shown, or written in a path, as it is gets locked. Its
//! troublesome bytes are shown as `\x0A` and a backslash as two, so that the
//! bytes can be told from what is shown.
use crate::domain::{Fault, FaultCode, MAX_ENTRY_ID};
use std::{borrow::Cow, fmt::Write};

/// How to show a name, and whether it is locked.
pub(crate) fn show(name: &[u8]) -> (String, bool) {
    if let Ok(name) = str::from_utf8(name)
        && !name.contains(|letter: char| letter == '/' || letter.is_control())
    {
        return (name.to_owned(), false);
    }
    let mut shown = String::with_capacity(name.len() + 8);
    let escape = |shown: &mut String, bytes: &[u8]| {
        for byte in bytes {
            let _ = write!(shown, r"\x{byte:02X}");
        }
    };
    for part in name.utf8_chunks() {
        for letter in part.valid().chars() {
            match letter {
                '\\' => shown.push_str(r"\\"),
                control if control.is_control() => {
                    escape(&mut shown, control.encode_utf8(&mut [0; 4]).as_bytes());
                }
                letter => shown.push(letter),
            }
        }
        escape(&mut shown, part.invalid());
    }
    (shown, true)
}

/// The bytes of a locked name.
fn unescape(shown: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(shown.len());
    let mut rest = shown.as_bytes();
    loop {
        let (byte, after) = match rest {
            [] => return bytes,
            [b'\\', b'x', high, low, after @ ..] => (digit(*high) << 4 | digit(*low), after),
            [b'\\', b'\\', after @ ..] => (b'\\', after),
            [byte, after @ ..] => (*byte, after),
        };
        bytes.push(byte);
        rest = after;
    }
}

fn digit(hex: u8) -> u8 {
    char::from(hex).to_digit(16).unwrap_or(0) as u8
}

/// What the server calls it.
pub(super) fn bytes(shown: &str, locked: bool) -> Cow<'_, [u8]> {
    if locked {
        unescape(shown).into()
    } else {
        shown.as_bytes().into()
    }
}

/// `r-` and the bytes of the name in hex.
pub(super) fn encode(shown: &str, locked: bool) -> String {
    let bytes = bytes(shown, locked);
    let mut id = String::with_capacity(2 + 2 * bytes.len());
    id.push_str("r-");
    for byte in bytes.iter() {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

pub(super) fn decode(id: &str) -> Result<Vec<u8>, Fault> {
    let invalid = || Fault::new(FaultCode::InvalidRequest);
    let hex = id.strip_prefix("r-").ok_or_else(invalid)?.as_bytes();
    let is_digit = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if hex.is_empty()
        || id.len() > MAX_ENTRY_ID
        || !hex.len().is_multiple_of(2)
        || !hex.iter().all(is_digit)
    {
        return Err(invalid());
    }
    let pairs = hex.as_chunks::<2>().0.iter();
    Ok(pairs
        .map(|[high, low]| digit(*high) << 4 | digit(*low))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_an_id_of_its_own_that_leads_back() {
        let names: [&[u8]; 10] = [
            b"notes.txt",
            "사진 1.jpg".as_bytes(),
            br"back\slash",
            br"a\xFFb",
            b"a\xFFb",
            b"a\\\xFF",
            br"\\\x00",
            b"\\\0",
            b"a\nb",
            b"a/b",
        ];
        let mut ids = Vec::new();
        for name in names {
            let (shown, locked) = show(name);
            assert!(!shown.contains(char::is_control), "{shown:?}");
            let id = encode(&shown, locked);
            assert_eq!(decode(&id).unwrap(), name, "{shown}");
            assert_eq!(*bytes(&shown, locked), *name);
            assert!(!ids.contains(&id), "{id}");
            ids.push(id);
        }
    }

    #[test]
    fn only_a_name_that_is_no_good_as_it_is_gets_locked() {
        for good in ["notes.txt", "사진", r"a\b", "-rf", " ", "a:b", "\u{202e}x"] {
            assert_eq!(show(good.as_bytes()), (good.to_owned(), false));
        }
        for (bad, shown) in [
            (&b"a\xFFb"[..], r"a\xFFb"),
            (b"\xEA\xB0", r"\xEA\xB0"),
            (b"a\nb", r"a\x0Ab"),
            ("a\u{85}b".as_bytes(), r"a\xC2\x85b"),
            (b"..\\\x01", r"..\\\x01"),
            (b"../up", "../up"),
        ] {
            assert_eq!(show(bad), (shown.to_owned(), true));
        }
    }

    #[test]
    fn an_id_that_was_not_given_out_is_refused() {
        let long = format!("r-{}", "61".repeat(MAX_ENTRY_ID / 2));
        for id in ["", "r-", "r-6", "r-6g", "r-6A", "w-0061", "r-é1", &long] {
            let fault = decode(id).unwrap_err();
            assert_eq!(fault.code, FaultCode::InvalidRequest, "{id}");
        }
    }
}
