//! Checks that a release was signed with ZergVOD's key: RSA-3072, PKCS#1 v1.5, SHA-256. A checksum
//! from the same release page is not enough, because whoever can replace the program can replace
//! that too. Only public numbers are used here, so nothing has to run in constant time.

use std::fs;
use std::io;
use std::path::Path;

use crate::updater::{sha256_file_hex, sha256_hex};

const LIMBS: usize = 96;
const BYTES: usize = LIMBS * 4;
/// Least significant part first.
type Number = [u32; LIMBS];

/// The key that signs all releases since 1.7.0. The exponent is 65537.
const MODULUS: &str = "rxnoSU1DQgX8Sk+asaGjfsbITc6Zcn6OqRGRmH4xIpcanFTafa/pJ180353LkkpW/r3oxp6R2//6vz/De6Vd32IDlu/V7n1iYBFMCZU7D9Xy1UROfQh+eWfjdgzrWDWgTCER1e3AzSsxGLR2+5CnY4xD68x4gUlbQyMBv+1hHk21wgGBq5PZ33VzwHf9VJIdfE3u/F11OL3uh9x/ruMGt6vQHlXTJq5VGilQkKhEVaMQeDeqXo1b9BZAA38EXWrgChvRcf7cOnwCgH2Mio4oWF3gId8+uNFHkPMc1Z9zuvNrhVDvyM6jHky3zn8/N6J+++JEwyFr+1s+dJqTsZwVMKcvpxrX5Fh8KzOE7clYgEGPI5VA7Vo0Wq/aAq/ZgAwGCg5MXqPgzURPcVVnAQoHyFzTCNUMF78BsFi2y3WO81H78uLc1Z9sPIAvZIRc+vbv/rJz4QgWRflMgWc5gGeUPFGJZts0V+4ljbF0PONkcnlB2xb5FCa7Xf/6ykh9q9AF";

/// Whether `signature` (base64) is ours for the file.
pub fn verify_file(file: &Path, signature: &str) -> io::Result<bool> {
    Ok(verify_sha256_hex(&sha256_file_hex(file)?, signature))
}

pub(crate) fn verify_bytes(data: &[u8], signature: &str) -> bool {
    verify_sha256_hex(&sha256_hex(data), signature)
}

/// `verify_file` with the signature in a file.
pub fn verify_file_with(file: &Path, signature_file: &Path) -> io::Result<bool> {
    verify_file(file, &fs::read_to_string(signature_file)?)
}

fn verify_sha256_hex(sha256_hex: &str, signature: &str) -> bool {
    let (Some(modulus), Some(signature)) = (number(MODULUS), number(signature)) else {
        return false;
    };
    is_less(&signature, &modulus)
        && expected_block(sha256_hex) == Some(to_bytes(&power_65537(&signature, &modulus)))
}

/// What a valid signature turns into.
fn expected_block(sha256_hex: &str) -> Option<[u8; BYTES]> {
    // Says "SHA-256, 32 bytes" in DER.
    const NAME: [u8; 19] = [
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    if sha256_hex.len() != 64 || !sha256_hex.is_ascii() {
        return None;
    }
    let mut block = [0xFF; BYTES];
    (block[0], block[1]) = (0, 1);
    let name_at = BYTES - 32 - NAME.len();
    block[name_at - 1] = 0;
    block[name_at..BYTES - 32].copy_from_slice(&NAME);
    for (i, byte) in block[BYTES - 32..].iter_mut().enumerate() {
        *byte = u8::from_str_radix(&sha256_hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(block)
}

fn number(base64: &str) -> Option<Number> {
    let bytes = decode_base64(base64.trim())?;
    let (chunks, []) = bytes.as_chunks::<4>() else {
        return None;
    };
    let mut out = [0; LIMBS];
    if chunks.len() != LIMBS {
        return None;
    }
    for (limb, chunk) in out.iter_mut().rev().zip(chunks) {
        *limb = u32::from_be_bytes(*chunk);
    }
    Some(out)
}

fn to_bytes(n: &Number) -> [u8; BYTES] {
    let mut out = [0; BYTES];
    for (chunk, limb) in out.as_chunks_mut::<4>().0.iter_mut().zip(n.iter().rev()) {
        *chunk = limb.to_be_bytes();
    }
    out
}

/// Reads both base64 alphabets, with or without padding.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0u32);
    for byte in text.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

fn is_less(a: &Number, b: &Number) -> bool {
    a.iter().rev().lt(b.iter().rev())
}

/// `a - b`, without the borrow of the last limb.
fn subtract(a: &mut Number, b: &Number) {
    let mut borrow = 0i64;
    for (x, y) in a.iter_mut().zip(b) {
        let d = i64::from(*x) - i64::from(*y) + borrow;
        *x = d as u32;
        borrow = d >> 32;
    }
}

/// `a * b / 2^3072 mod n`, after Montgomery. `n` is odd and `inverse` is `-1/n mod 2^32`.
fn multiply(a: &Number, b: &Number, n: &Number, inverse: u32) -> Number {
    let mut t = [0u32; LIMBS + 2];
    for &x in a {
        let mut carry = 0u64;
        for (limb, &y) in t.iter_mut().zip(b) {
            carry += u64::from(*limb) + u64::from(x) * u64::from(y);
            *limb = carry as u32;
            carry >>= 32;
        }
        carry += u64::from(t[LIMBS]);
        t[LIMBS] = carry as u32;
        t[LIMBS + 1] = (carry >> 32) as u32;

        let m = t[0].wrapping_mul(inverse);
        let mut carry = (u64::from(t[0]) + u64::from(m) * u64::from(n[0])) >> 32;
        for i in 1..LIMBS {
            carry += u64::from(t[i]) + u64::from(m) * u64::from(n[i]);
            t[i - 1] = carry as u32;
            carry >>= 32;
        }
        carry += u64::from(t[LIMBS]);
        t[LIMBS - 1] = carry as u32;
        t[LIMBS] = t[LIMBS + 1] + (carry >> 32) as u32;
    }
    let mut out = [0; LIMBS];
    out.copy_from_slice(&t[..LIMBS]);
    if t[LIMBS] != 0 || !is_less(&out, n) {
        subtract(&mut out, n);
    }
    out
}

fn power_65537(base: &Number, n: &Number) -> Number {
    // Newton's method doubles the number of right bits each time.
    let mut inverse = 1u32;
    for _ in 0..5 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(n[0].wrapping_mul(inverse)));
    }
    let inverse = inverse.wrapping_neg();

    // 2^6144 mod n, by doubling.
    let mut square = [0; LIMBS];
    square[0] = 1;
    for _ in 0..2 * 32 * LIMBS {
        let mut top = 0;
        for limb in &mut square {
            (*limb, top) = (*limb << 1 | top, *limb >> 31);
        }
        if top != 0 || !is_less(&square, n) {
            subtract(&mut square, n);
        }
    }

    let base = multiply(base, &square, n, inverse);
    let mut power = base;
    for _ in 0..16 {
        power = multiply(&power, &power, n, inverse);
    }
    power = multiply(&power, &base, n, inverse);
    let mut one = [0; LIMBS];
    one[0] = 1;
    multiply(&power, &one, n, inverse)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ZergVOD.exe` 4.1.0 as published.
    const HASH: &str = "33f1f4f161c9902d136af5c525d20e4b540572c6b2648f084b8c05b1a083f2f3";
    const SIGNATURE: &str = "o7rZMmaKyQ2a3Q901/IqvNk26FVEjFFIsfeSYju2Bkn+aLP+n6vu7aN+LV+qgzVvBXbvJrc6K1E7kt8JOlYPsLUYN9TDzhQ95jNk45MVuGgnKzNfQnL5ET9bkG6eHdqxINH3iJBYRdZFIUDE2gZTA+lygKFMx6fwlkuTCpF7zH4dOpo6GjdyKGYWk2iXjLwsLmjqie9rpXEgEaJFeq3dxMKcuRTak9HX8ukeorO4BRrWAyl562Xck6to9B77gV+VHjcEUBL4SbCq7z7Wz9jXC8gIuxcgTwKMvOsPhVL57XwsUT8hJSswQWM6fX7PvQW4snBaSKRFMq6j8dE4fzYJiC9KGhR9RJ4VjsO2KlUZ/3A0YKM2QRDsnvhWZVRcTVV2kZaqLKnhMrz1V3Sb1Is6Jt4jWnVqAEFqBWMs8Pp2m42cnTpY0hK8A81Bk9xC0d024NQeqv222KZGUXvbMfDwAhVeZap/WiLfpZJ1qFnscMJpBUhk8yMaWkADpGQ5asPq";

    #[test]
    fn accepts_a_published_release_and_nothing_else() {
        assert!(verify_sha256_hex(HASH, SIGNATURE));
        assert!(verify_sha256_hex(HASH, &format!("  {SIGNATURE}\r\n")));
        let other = HASH.replacen('3', "4", 1);
        assert!(!verify_sha256_hex(&other, SIGNATURE));
        assert!(!verify_sha256_hex(HASH, &SIGNATURE.replacen('o', "p", 1)));
        assert!(!verify_sha256_hex(HASH, &SIGNATURE[4..]));
        assert!(!verify_sha256_hex(HASH, MODULUS), "not below the modulus");
        for text in ["", "AAAA", "not base64!", &"A".repeat(512)] {
            assert!(!verify_sha256_hex(HASH, text), "{text}");
        }
        assert!(!verify_sha256_hex("", SIGNATURE));
        assert!(!verify_sha256_hex(&"\u{e4}".repeat(32), SIGNATURE));
    }

    #[test]
    fn a_changed_file_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let [file, signature] = ["a.exe", "a.exe.sig"].map(|n| dir.path().join(n));
        fs::write(&file, "changed").expect("write");
        fs::write(&signature, SIGNATURE).expect("write");
        assert!(!verify_file_with(&file, &signature).expect("read"));
        assert!(!verify_bytes(b"changed", SIGNATURE));
        assert!(verify_file_with(&file, &dir.path().join("none")).is_err());
    }

    #[test]
    fn reads_both_base64_alphabets() {
        assert_eq!(decode_base64("aGk/Pz4+"), Some(b"hi??>>".to_vec()));
        assert_eq!(decode_base64("aGk_Pz4-"), Some(b"hi??>>".to_vec()));
        assert_eq!(decode_base64("YQ=="), Some(b"a".to_vec()));
        assert_eq!(decode_base64("Y Q"), None);
    }
}
