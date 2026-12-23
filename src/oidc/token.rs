//! A JWT read as data: three parts, a header and a set of claims. Nothing here checks a
//! signature or a value. It takes outside input, so it stands alone (no `crate::` paths)
//! and has a fuzz target.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value};

/// Larger than any ID token a provider sends.
pub const MAX_LEN: usize = 16 * 1024;
const MAX_TEXT: usize = 2048;
/// The most names a `groups` claim may list, and the longest name we keep, in bytes. An admin
/// can type no longer one, so a longer one matches nothing anyway.
const MAX_GROUPS: usize = 1000;
const MAX_GROUP: usize = 512;

pub struct Header {
    pub alg: String,
    pub kid: Option<String>,
}

/// Only the claims the checks need. A claim of the wrong type is an error when it matters
/// to security, and absent when it is only for display.
#[derive(Default)]
pub struct Claims {
    pub iss: Option<String>,
    pub sub: Option<String>,
    pub aud: Vec<String>,
    pub azp: Option<String>,
    pub exp: Option<i64>,
    pub iat: Option<i64>,
    pub nbf: Option<i64>,
    pub nonce: Option<String>,
    pub at_hash: Option<String>,
    pub email: Option<String>,
    /// Only a JSON `true` counts. The text "true" does not.
    pub email_verified: bool,
    pub hd: Option<String>,
    pub name: Option<String>,
    /// The address of the person's picture.
    pub picture: Option<String>,
    /// The `groups` claim, as [`groups`] reads it. Only a provider with group rules looks.
    pub groups: Option<Vec<String>>,
}

pub struct Jwt {
    pub header: Header,
    pub claims: Claims,
    /// `header.payload` as sent: what the signature covers.
    pub signed: String,
    pub signature: Vec<u8>,
}

type Fail = &'static str;

fn object(part: &str) -> Result<Map<String, Value>, Fail> {
    let bytes = URL_SAFE_NO_PAD.decode(part).map_err(|_| "not base64url")?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err("not a JSON object"),
    }
}

fn text(map: &Map<String, Value>, key: &str) -> Result<Option<String>, Fail> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.len() <= MAX_TEXT => Ok(Some(s.clone())),
        Some(_) => Err("a claim has the wrong type or is too long"),
    }
}

fn display(map: &Map<String, Value>, key: &str) -> Option<String> {
    match map.get(key) {
        Some(Value::String(s)) if s.len() <= MAX_TEXT => Some(s.clone()),
        _ => None,
    }
}

/// A `groups` claim: one name, or a list of names. `None`: there is no such claim. Anything
/// else, or a longer list than we take, is no group at all, so that what cannot be read grants
/// nothing.
pub fn groups(claim: Option<&Value>) -> Option<Vec<String>> {
    let read: Option<Vec<String>> = match claim? {
        Value::String(one) => Some(vec![one.clone()]),
        Value::Array(list) if list.len() <= MAX_GROUPS => {
            list.iter().map(|v| v.as_str().map(str::to_owned)).collect()
        }
        _ => None,
    };
    let mut names = read.unwrap_or_default();
    names.retain(|n| n.len() <= MAX_GROUP);
    Some(names)
}

/// A NumericDate: whole or fractional seconds.
fn date(map: &Map<String, Value>, key: &str) -> Result<Option<i64>, Fail> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => Ok(Some(
            n.as_i64()
                .or_else(|| n.as_u64().map(|_| i64::MAX))
                .or_else(|| n.as_f64().map(|f| f.floor() as i64))
                .ok_or("a date is not a number")?,
        )),
        Some(_) => Err("a date is not a number"),
    }
}

fn audience(map: &Map<String, Value>) -> Result<Vec<String>, Fail> {
    match map.get("aud") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) if s.len() <= MAX_TEXT => Ok(vec![s.clone()]),
        Some(Value::Array(list)) if list.len() <= 16 => list
            .iter()
            .map(|v| match v {
                Value::String(s) if s.len() <= MAX_TEXT => Ok(s.clone()),
                _ => Err("aud holds a non-text value"),
            })
            .collect(),
        Some(_) => Err("aud has the wrong type"),
    }
}

pub fn parse(token: &str) -> Result<Jwt, Fail> {
    if token.len() > MAX_LEN {
        return Err("token too large");
    }
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("not a three-part token");
    };
    let header = object(head)?;
    // An extension the sender says we must understand, and we do not.
    if header.contains_key("crit") {
        return Err("critical header");
    }
    let alg = text(&header, "alg")?.ok_or("no alg")?;
    let kid = text(&header, "kid")?;
    let claims = object(body)?;
    let signature = URL_SAFE_NO_PAD.decode(sig).map_err(|_| "not base64url")?;
    Ok(Jwt {
        header: Header { alg, kid },
        claims: Claims {
            iss: text(&claims, "iss")?,
            sub: text(&claims, "sub")?,
            aud: audience(&claims)?,
            azp: text(&claims, "azp")?,
            exp: date(&claims, "exp")?,
            iat: date(&claims, "iat")?,
            nbf: date(&claims, "nbf")?,
            nonce: text(&claims, "nonce")?,
            at_hash: text(&claims, "at_hash")?,
            email: display(&claims, "email"),
            email_verified: matches!(claims.get("email_verified"), Some(Value::Bool(true))),
            hd: display(&claims, "hd"),
            name: display(&claims, "name"),
            picture: display(&claims, "picture"),
            groups: groups(claims.get("groups")),
        },
        signed: format!("{head}.{body}"),
        signature,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(header: &str, claims: &str) -> String {
        let b = |s: &str| URL_SAFE_NO_PAD.encode(s);
        format!(
            "{}.{}.{}",
            b(header),
            b(claims),
            URL_SAFE_NO_PAD.encode("sig")
        )
    }

    #[test]
    fn reads_the_claims_it_needs() {
        let t = jwt(
            r#"{"alg":"RS256","kid":"k1"}"#,
            r#"{"iss":"i","sub":"s","aud":["a","b"],"exp":10.7,"iat":1,"email":"a@b.c","email_verified":true,"hd":5}"#,
        );
        let j = parse(&t).unwrap();
        assert_eq!(
            (j.header.alg.as_str(), j.header.kid.as_deref()),
            ("RS256", Some("k1"))
        );
        assert_eq!(j.claims.aud, ["a", "b"]);
        assert_eq!(j.claims.exp, Some(10));
        assert!(j.claims.email_verified);
        // A display claim of the wrong type is absent, not an error.
        assert_eq!(j.claims.hd, None);
        assert_eq!(j.signed, t.rsplit_once('.').unwrap().0);
    }

    #[test]
    fn a_groups_claim_is_a_name_or_a_list_of_names_and_anything_else_is_no_group() {
        let of = |claim: &str| {
            let t = jwt(r#"{"alg":"RS256"}"#, &format!(r#"{{"groups":{claim}}}"#));
            parse(&t).unwrap().claims.groups
        };
        let names = |list: &[&str]| Some(list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(of(r#""CI admins""#), names(&["CI admins"]));
        assert_eq!(of(r#"["a","b b"]"#), names(&["a", "b b"]));
        for unreadable in [
            "null",
            "7",
            "true",
            r#"{"a":1}"#,
            r#"["a",1]"#,
            r#"[["a"]]"#,
        ] {
            assert_eq!(of(unreadable), names(&[]), "{unreadable}");
        }
        let long = "x".repeat(MAX_GROUP + 1);
        assert_eq!(of(&format!(r#"["{long}","a"]"#)), names(&["a"]));
        let many = vec![r#""a""#; MAX_GROUPS + 1].join(",");
        assert_eq!(of(&format!("[{many}]")), names(&[]));
        // No claim at all is not the same: userinfo may have it.
        assert_eq!(
            parse(&jwt(r#"{"alg":"RS256"}"#, "{}"))
                .unwrap()
                .claims
                .groups,
            None
        );
    }

    #[test]
    fn refuses_what_is_not_a_token() {
        for bad in [
            "".to_owned(),
            "a.b".to_owned(),
            "a.b.c.d".to_owned(),
            "x".repeat(MAX_LEN + 1),
            jwt("[]", "{}"),
            jwt(r#"{"alg":"RS256","crit":["b64"]}"#, "{}"),
            jwt(r#"{"kid":"k"}"#, "{}"),
            jwt(r#"{"alg":7}"#, "{}"),
            jwt(r#"{"alg":"RS256"}"#, r#"{"aud":[1]}"#),
            jwt(r#"{"alg":"RS256"}"#, r#"{"exp":"soon"}"#),
            jwt(r#"{"alg":"RS256"}"#, r#"{"iss":["a"]}"#),
            format!("{}=.e30.c2ln", URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#)),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        // The text "true" is not a verified email.
        let t = jwt(r#"{"alg":"RS256"}"#, r#"{"email_verified":"true"}"#);
        assert!(!parse(&t).unwrap().claims.email_verified);
    }

    #[test]
    fn garbage_never_panics() {
        let mut seed = 7u64;
        for _ in 0..2000 {
            let len = seed as usize % 64;
            let junk: String = (0..len)
                .map(|_| {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    b"ab.=_-AZ09{}\""
                        .get((seed >> 33) as usize % 14)
                        .copied()
                        .unwrap_or(b'.') as char
                })
                .collect();
            let _ = parse(&junk);
        }
    }
}
