use crate::error::{AppError, AppResult};
use base64::Engine as _;

const MIN_KEYSTREAM_BYTES: usize = 16;

/// Find the encrypted filename token and its byte range inside a Mouflon v2 segment URL.
fn encrypted_token_range(encoded_url: &str) -> Option<(&str, std::ops::Range<usize>)> {
    let suffix_end = encoded_url
        .find('?')
        .or_else(|| encoded_url.find('#'))
        .unwrap_or(encoded_url.len());
    let before_suffix = &encoded_url[..suffix_end];
    let mp4_end = before_suffix.strip_suffix(".mp4")?;
    let end = mp4_end.len();
    let seq_sep = mp4_end.rfind('_')?;
    let seq = &mp4_end[seq_sep + 1..];
    let seq_ok = !seq.is_empty()
        && seq
            .split("_part")
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !seq_ok {
        return None;
    }
    let before_seq = &mp4_end[..seq_sep];
    let token_sep = before_seq.rfind('_')?;
    let token_start = token_sep + 1;
    if token_start >= end - 1 || token_start >= seq_sep {
        return None;
    }
    let token = &encoded_url[token_start..seq_sep];
    if token.is_empty() {
        return None;
    }
    Some((token, token_start..seq_sep))
}

pub fn decrypt_mouflon_url(encoded_url: &str, keystream: &[u8]) -> AppResult<String> {
    if keystream.is_empty() {
        return Err(AppError::new(
            "MOULFON_KEY_MISSING",
            t!("mouflon.keystream_empty").to_string(),
        ));
    }
    let (token, range) = encrypted_token_range(encoded_url).ok_or_else(|| {
        AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("mouflon.encrypted_url_unrecognized").to_string(),
        )
    })?;
    let mut reversed: String = token.chars().rev().collect();
    while reversed.len() % 4 != 0 {
        reversed.push('=');
    }
    let cipher = base64::engine::general_purpose::STANDARD
        .decode(reversed.as_bytes())
        .map_err(|_| {
            AppError::new(
                "MOULFON_DECRYPT_FAILED",
                t!("mouflon.token_decode_failed").to_string(),
            )
        })?;
    let plain: Vec<u8> = cipher
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ keystream[i % keystream.len()])
        .collect();
    let plain = String::from_utf8(plain).map_err(|_| {
        AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("mouflon.decrypted_not_text").to_string(),
        )
    })?;
    if plain.is_empty()
        || plain
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("mouflon.decrypted_invalid").to_string(),
        ));
    }
    let mut out = String::with_capacity(encoded_url.len() + plain.len());
    out.push_str(&encoded_url[..range.start]);
    out.push_str(&plain);
    out.push_str(&encoded_url[range.end..]);
    Ok(out)
}

pub fn append_mouflon_pair(url: &str, psch: &str, pkey: &str) -> AppResult<String> {
    if !valid_token(psch) || !valid_token(pkey) {
        return Err(AppError::new(
            "MOULFON_DECRYPT_FAILED",
            t!("mouflon.invalid_params").to_string(),
        ));
    }
    let Ok(mut parsed) = url::Url::parse(url) else {
        let sep = if url.contains('?') { '&' } else { '?' };
        return Ok(format!("{url}{sep}psch={psch}&pkey={pkey}"));
    };
    // Replace any existing psch/pkey while retaining all other query parameters.
    let retained: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(key, _)| key != "psch" && key != "pkey")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    parsed.set_query(None);
    {
        let mut query = parsed.query_pairs_mut();
        for (key, value) in retained {
            query.append_pair(&key, &value);
        }
        query.append_pair("psch", psch);
        query.append_pair("pkey", pkey);
    }
    Ok(parsed.to_string())
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

pub fn parse_keystream_hex(text: &str) -> std::result::Result<Vec<u8>, String> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return Err(t!("mouflon.keystream_hex_odd_length").to_string());
    }
    let bytes = hex::decode(text).map_err(|_| t!("mouflon.keystream_hex_invalid").to_string())?;
    if bytes.len() < MIN_KEYSTREAM_BYTES {
        return Err(t!(
            "mouflon.keystream_too_short",
            min = MIN_KEYSTREAM_BYTES.to_string(),
            actual = bytes.len().to_string()
        )
        .to_string());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn key_for_pdkey(pdkey: &str) -> Vec<u8> {
        Sha256::digest(pdkey.as_bytes()).to_vec()
    }

    fn encrypt_token(plain: &str, keystream: &[u8]) -> String {
        let xor: Vec<u8> = plain
            .as_bytes()
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ keystream[i % keystream.len()])
            .collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(xor);
        b64.trim_end_matches('=').chars().rev().collect()
    }

    #[test]
    fn decrypts_mouflon_v2_token_and_rejects_bad_key() {
        let ks = key_for_pdkey("test-pdkey-123");
        let token = encrypt_token("SegmentPlainToken", &ks);
        let url =
            format!("https://media-hls.example/197467228/197467228_297_{token}_1798338090.mp4");
        let out = decrypt_mouflon_url(&url, &ks).unwrap();
        assert!(out.contains("_297_SegmentPlainToken_1798338090.mp4"));
        let err = decrypt_mouflon_url(&url, &key_for_pdkey("wrong-key")).unwrap_err();
        assert_eq!(err.code, "MOULFON_DECRYPT_FAILED");
    }

    #[test]
    fn parses_keystream_hex() {
        let ks_hex = "00112233445566778899aabbccddeeff";
        let ks = parse_keystream_hex(ks_hex).unwrap();
        assert_eq!(ks.len(), 16);
        assert!(parse_keystream_hex("abcd").is_err());
        assert!(parse_keystream_hex("zz").is_err());
    }

    #[test]
    fn appends_pair_and_preserves_existing_query() {
        let url =
            "https://media-hls.example/live.m3u8?playlistType=standard&preferredVideoCodec=h264";
        let out = append_mouflon_pair(url, "v2", "abc123").unwrap();
        assert!(out.contains("playlistType=standard"));
        assert!(out.contains("preferredVideoCodec=h264"));
        assert!(out.contains("psch=v2"));
        assert!(out.contains("pkey=abc123"));
        assert_eq!(
            append_mouflon_pair(url, "v2", "abc123")
                .unwrap()
                .matches("psch=")
                .count(),
            1
        );
    }
}
