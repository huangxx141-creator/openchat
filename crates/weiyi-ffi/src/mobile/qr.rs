use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use qrcode::{Color, EcLevel, QrCode};
use weiyi_protocol::constants::INVITE_CODE_PREFIX;

const QR_MAGIC: &[u8] = b"OCQ\x01";
const MAX_JSON: usize = 12 * 1024;

pub fn modules(invite: &str) -> Option<Vec<u8>> {
    encode(invite, false)
}
pub fn encode(invite: &str, legacy: bool) -> Option<Vec<u8>> {
    let body = invite.strip_prefix(INVITE_CODE_PREFIX)?;
    if body.len() > MAX_JSON * 4 / 3 {
        return None;
    }
    let compact = if !legacy {
        URL_SAFE_NO_PAD
            .decode(body)
            .ok()
            .filter(|v| v.starts_with(b"{"))
            .map(|bytes| {
                let mut data = QR_MAGIC.to_vec();
                data.extend(miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 6));
                data
            })
    } else {
        None
    };
    let payload = compact.as_deref().unwrap_or(invite.as_bytes());
    let code = QrCode::with_error_correction_level(payload, EcLevel::M)
        .or_else(|_| QrCode::with_error_correction_level(payload, EcLevel::L))
        .ok()?;
    Some(
        code.to_colors()
            .into_iter()
            .map(|c| u8::from(c == Color::Dark))
            .collect(),
    )
}
pub fn read(w: usize, h: usize, y: &[u8]) -> Option<String> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 || w.checked_mul(h)? != y.len() {
        return None;
    }
    let mut decoder = quircs::Quirc::default();
    for code in decoder.identify(w, h, y).flatten() {
        if let Ok(data) = code.decode() {
            if let Some(code) = decode_payload(&data.payload) {
                return Some(code);
            }
        }
    }
    None
}

fn decode_payload(payload: &[u8]) -> Option<String> {
    if let Some(encoded) = payload.strip_prefix(QR_MAGIC) {
        let raw =
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(encoded, MAX_JSON).ok()?;
        if !raw.starts_with(b"{") {
            return None;
        }
        Some(format!(
            "{INVITE_CODE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(raw)
        ))
    } else {
        let s = std::str::from_utf8(payload).ok()?;
        (s.len() <= 2953 && s.starts_with(INVITE_CODE_PREFIX)).then(|| s.to_owned())
    }
}

#[test]
fn compact_transport_rejects_oversize_corrupt_and_external_payloads() {
    let mut large = vec![b'a'; MAX_JSON + 1];
    large[0] = b'{';
    let mut data = QR_MAGIC.to_vec();
    data.extend(miniz_oxide::deflate::compress_to_vec_zlib(&large, 6));
    assert!(decode_payload(&data).is_none());
    assert!(decode_payload(b"OCQ\x01not-a-zlib-frame").is_none());
    assert!(decode_payload(b"https://example.invalid").is_none());
}

#[test]
fn preview_image_roundtrip_and_non_invite_rejection() {
    let s = "weiyi:v1:invite:test-only-not-a-signed-invitation";
    let code = modules(s).unwrap();
    let n = code.len().isqrt();
    let side = (n + 8) * 4;
    let mut image = vec![255; side * side];
    for y in 0..n * 4 {
        for x in 0..n * 4 {
            image[(y + 16) * side + x + 16] = if code[y / 4 * n + x / 4] != 0 { 0 } else { 255 };
        }
    }
    assert_eq!(read(side, side, &image).as_deref(), Some(s));
    assert!(modules("https://example.org").is_none());
    assert!(read(2049, 1, &[]).is_none());
}
