//! The sign-in Antigravity keeps in the login keychain: service `gemini`, in one of two entries.
//! Signing in on a recent desktop makes a "unified" sign-in (`"unified": true`), kept as
//! `antigravity-unified`; the older kind is kept as `antigravity`. Antigravity's own flag file says
//! which is current: there, the unified one; gone, the older one (read in 2.43.1 and agy 1.6.6,
//! 12-31). The two are for different OAuth clients, so each only works in its own entry; one
//! account's two kinds share its plan and quota.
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
const ACCOUNT: &str = "antigravity";
const UNIFIED_ACCOUNT: &str = "antigravity-unified";
/// The flag file, from the home folder; empty.
pub const UNIFIED_FLAG: &str = ".gemini/antigravity-unified-session";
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

/// The keychain entry of a unified sign-in, or of one of the older kind.
pub fn account(unified: bool) -> &'static str {
    if unified { UNIFIED_ACCOUNT } else { ACCOUNT }
}

pub fn unified(credential: &Value) -> bool {
    credential["unified"] == true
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

/// A sign-in in Antigravity's own shape, from the tokens another holder of the same login gave
/// (an external source): what the language server reads as one it wrote.
pub fn record(access: &str, refresh: &str, expires_at: u64, email: &str) -> Value {
    let now = crate::status::now();
    serde_json::json!({
        "token": {"access_token": access, "token_type": "Bearer", "refresh_token": refresh,
                  "expiry": utc(expires_at), "expires_in": expires_at.saturating_sub(now)},
        "auth_method": "consumer",
        "id_token_email": email,
    })
}

/// RFC 3339 in UTC, as Go's time package reads it.
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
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
    fn a_record_from_given_tokens_reads_back_as_a_sign_in_of_its_email() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(1_796_652_000), "2026-12-07T14:00:00Z");
        assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
        let made = record(
            "ya29.synthetic",
            "1//synthetic-x",
            1_796_652_000,
            "nova@example.com",
        );
        let back = decode(encode(&made).unwrap().as_bytes()).unwrap();
        assert_eq!(refresh_token(&back), Some("1//synthetic-x"));
        assert_eq!(email(&back).as_deref(), Some("nova@example.com"));
        assert_eq!(back["token"]["expiry"], "2026-12-07T14:00:00Z");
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
