//! The sign-in Antigravity keeps in the login keychain: service `gemini`, account `antigravity`.
//! The desktop app's language server (and the agy CLI) read and write it through zalando/go-keyring,
//! which on macOS runs /usr/bin/security and stores `go-keyring-base64:` + base64 of the JSON
//! `{token{access_token,token_type,refresh_token,expiry,expires_in},auth_method,id_token_email,
//! writer_id}` (1.5 / 2.38; older versions kept `id_token` instead of `id_token_email`).
//! Google does not rotate the refresh token on renewal, so a copy stays usable after the language
//! server renews its own (seen 12-07). Nothing here logs or returns a credential.
use crate::platform::Result;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::Value;

pub const SERVICE: &str = "gemini";
pub const ACCOUNT: &str = "antigravity";
const PREFIX: &str = "go-keyring-base64:";

/// The JSON of a keychain value (prefixed base64, or bare JSON as other platforms store it).
pub fn decode(raw: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| "Antigravity 登录格式无效")?
        .trim();
    let json = match text.strip_prefix(PREFIX) {
        Some(encoded) => STANDARD
            .decode(encoded)
            .map_err(|_| "Antigravity 登录格式无效")?,
        None => text.as_bytes().to_vec(),
    };
    let value: Value = serde_json::from_slice(&json).map_err(|_| "Antigravity 登录格式无效")?;
    if !value.is_object() || refresh_token(&value).is_none() {
        return Err("Antigravity 登录里没有长期凭据");
    }
    Ok(value)
}

/// What go-keyring writes on macOS, so the language server reads it as its own.
pub fn encode(credential: &Value) -> Result<String> {
    let json = serde_json::to_vec(credential).map_err(|_| "Antigravity 登录格式无效")?;
    Ok(format!("{PREFIX}{}", STANDARD.encode(json)))
}

pub fn refresh_token(credential: &Value) -> Option<&str> {
    credential
        .pointer("/token/refresh_token")?
        .as_str()
        .filter(|token| !token.is_empty())
}

/// The Google account a sign-in belongs to: `id_token_email`, or the `email` claim of an older
/// `id_token` (decoded, not verified: the language server got it from Google itself).
pub fn email(credential: &Value) -> Option<String> {
    if let Some(email) = credential["id_token_email"].as_str() {
        return normalize(email);
    }
    let payload = credential["id_token"].as_str()?.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    normalize(claims["email"].as_str()?)
}

fn normalize(email: &str) -> Option<String> {
    let email = email.trim().to_ascii_lowercase();
    (email.len() <= 320 && email.contains('@') && !email.contains(char::is_whitespace))
        .then_some(email)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(email: &str, refresh: &str) -> Value {
        json!({"token":{"access_token":"ya29.synthetic","token_type":"Bearer","refresh_token":refresh,
            "expiry":"2026-12-07T20:00:12+08:00","expires_in":3599},"auth_method":"consumer",
            "id_token_email":email,"writer_id":"w"})
    }

    #[test]
    fn round_trips_what_go_keyring_writes() {
        let credential = sample("Nova@Example.com", "1//synthetic-a");
        let raw = encode(&credential).unwrap();
        assert!(raw.starts_with(PREFIX));
        assert_eq!(decode(raw.as_bytes()).unwrap(), credential);
        assert_eq!(email(&credential).as_deref(), Some("nova@example.com"));
        assert_eq!(
            decode(b"{\"token\":{\"refresh_token\":\"r\"}}\n").unwrap()["token"]["refresh_token"],
            "r"
        );
    }

    #[test]
    fn refuses_values_without_a_long_lived_credential() {
        assert!(decode(b"go-keyring-base64:!!!").is_err());
        assert!(decode(b"[1]").is_err());
        assert!(decode(b"{\"token\":{\"access_token\":\"a\"}}").is_err());
        assert!(decode(b"").is_err());
    }

    #[test]
    fn reads_the_email_claim_of_an_older_id_token() {
        let claims = URL_SAFE_NO_PAD.encode(br#"{"email":"Orbit@Example.com","sub":"1"}"#);
        let credential =
            json!({"token":{"refresh_token":"r"},"id_token":format!("e30.{claims}.sig")});
        assert_eq!(email(&credential).as_deref(), Some("orbit@example.com"));
        assert_eq!(email(&json!({"token":{"refresh_token":"r"}})), None);
    }
}
