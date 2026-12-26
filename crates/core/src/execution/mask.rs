//! 비밀정보 마스킹 (Spec §15.1, SAFE-04, OD-37). Provider 이벤트와 검증 로그를 저장하기 전에 가립니다.
//!
//! - Core가 아는 비밀(살아 있는 Task MCP 연결 토큰 등)은 값 그대로 찾아 `[masked:known-secret]`으로 바꿉니다.
//! - 흔한 형식은 모양으로 찾습니다: API 키 접두사(`sk-`·`ghp_`·`github_pat_`·`xoxb-`·`AKIA`·`AIza`·`glpat-` 등),
//!   `Bearer <토큰>`, PEM 개인 키 블록, 이름이 비밀을 뜻하는 대입(`API_KEY=…`·`"password": "…"` 등)의 값.
//! - 바꾼 자리는 `[masked:<종류>]`로 남겨 원문이 아님을 알 수 있게 합니다. 16진수 Digest·Commit은 모양만으로 가리지 않습니다.

use serde_json::Value;

/// 지금 가려야 하는 비밀 값을 알려 줍니다. 비어 있거나 8자보다 짧은 값은 무시합니다.
pub trait SecretSource: Send + Sync {
    fn secrets(&self) -> Vec<String>;
}

/// 접두사와 그 뒤에 와야 하는 최소 길이입니다.
const PREFIXES: &[(&str, usize, &str)] = &[
    ("sk-ant-", 16, "api-key"),
    ("sk-proj-", 16, "api-key"),
    ("sk-", 20, "api-key"),
    ("github_pat_", 20, "github-token"),
    ("ghp_", 20, "github-token"),
    ("gho_", 20, "github-token"),
    ("ghu_", 20, "github-token"),
    ("ghs_", 20, "github-token"),
    ("ghr_", 20, "github-token"),
    ("glpat-", 16, "gitlab-token"),
    ("xoxb-", 10, "slack-token"),
    ("xoxp-", 10, "slack-token"),
    ("xoxa-", 10, "slack-token"),
    ("xoxr-", 10, "slack-token"),
    ("xoxs-", 10, "slack-token"),
    ("AKIA", 16, "aws-key"),
    ("ASIA", 16, "aws-key"),
    ("AIza", 30, "google-key"),
];

/// 이름이 이 낱말로 끝나면 그 대입의 값을 가립니다(대소문자 무시, `_`·`-` 무시).
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "secretkey",
    "privatekey",
    "clientsecret",
    "credentials",
];

fn secret_name(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    !name.is_empty() && SECRET_NAMES.iter().any(|w| name.ends_with(w))
}

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn bearer_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '/' | '=')
}

/// 글 하나를 가립니다. 바뀌었으면 두 번째 값이 참입니다.
pub fn mask_text(text: &str, known: &[String]) -> (String, bool) {
    let mut out = text.to_owned();
    for secret in known.iter().filter(|s| s.len() >= 8) {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[masked:known-secret]");
        }
    }
    out = mask_pem(&out);
    out = mask_prefixes(&out);
    out = mask_bearer(&out);
    out = mask_assignments(&out);
    let changed = out != text;
    (out, changed)
}

/// JSON 값 안의 모든 문자열을 가립니다. 객체 키는 그대로 둡니다. 바뀌었으면 참입니다.
pub fn mask_value(value: &mut Value, known: &[String]) -> bool {
    match value {
        Value::String(s) => {
            let (masked, changed) = mask_text(s, known);
            if changed {
                *s = masked;
            }
            changed
        }
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |acc, v| mask_value(v, known) | acc),
        Value::Object(map) => map.iter_mut().fold(false, |acc, (key, v)| {
            // 키 이름이 비밀을 뜻하면 문자열 값 전체를 가립니다.
            if let Value::String(s) = v
                && s.len() >= 8
                && !s.starts_with("[masked:")
                && secret_name(key)
            {
                *s = "[masked:secret-value]".into();
                return true;
            }
            mask_value(v, known) | acc
        }),
        _ => false,
    }
}

fn mask_pem(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN ") {
        // 머리줄: `-----BEGIN <종류>-----`
        let Some(close) = rest[start + 11..].find("-----") else {
            break;
        };
        let header_end = start + 11 + close + 5;
        let header = &rest[start..header_end];
        if !header.contains("PRIVATE KEY") {
            out.push_str(&rest[..header_end]);
            rest = &rest[header_end..];
            continue;
        }
        let end = rest[header_end..]
            .find("-----END ")
            .and_then(|e| {
                let from = header_end + e + 9;
                rest[from..].find("-----").map(|t| from + t + 5)
            })
            .unwrap_or(rest.len());
        out.push_str(&rest[..start]);
        out.push_str("[masked:private-key]");
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn mask_prefixes(text: &str) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        // 앞 글자가 토큰 글자면 단어 중간이므로 건너뜁니다.
        let boundary = i == 0 || !token_char(chars[i - 1].1);
        if boundary {
            let here = &text[pos..];
            if let Some((prefix, min, kind)) = PREFIXES.iter().find(|(p, _, _)| here.starts_with(p))
            {
                let tail = here[prefix.len()..]
                    .chars()
                    .take_while(|c| token_char(*c))
                    .count();
                if tail >= *min {
                    out.push_str(&format!("[masked:{kind}]"));
                    i += prefix.chars().count() + tail;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn mask_bearer(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = ["Bearer ", "bearer "]
            .iter()
            .filter_map(|w| rest.find(w).map(|i| (i, w.len())))
            .min();
        let Some((at, len)) = found else {
            break;
        };
        let start = at + len;
        let token: usize = rest[start..]
            .chars()
            .take_while(|c| bearer_char(*c))
            .map(char::len_utf8)
            .sum();
        out.push_str(&rest[..start]);
        if token >= 16 && !rest[start..start + token].starts_with("[masked:") {
            out.push_str("[masked:bearer-token]");
        } else {
            out.push_str(&rest[start..start + token]);
        }
        rest = &rest[start + token..];
    }
    out.push_str(rest);
    out
}

/// `NAME=value`, `NAME: value`, `"name": "value"` 꼴에서 이름이 비밀을 뜻하면 값을 가립니다.
fn mask_assignments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c != b'=' && c != b':' {
            i += 1;
            continue;
        }
        // 이름: 바로 앞(따옴표 하나 허용)의 식별자
        let mut name_end = i;
        if name_end > 0 && matches!(bytes[name_end - 1], b'"' | b'\'') {
            name_end -= 1;
        }
        let mut name_start = name_end;
        while name_start > 0
            && (bytes[name_start - 1].is_ascii_alphanumeric()
                || matches!(bytes[name_start - 1], b'_' | b'-' | b'.'))
        {
            name_start -= 1;
        }
        if !secret_name(&text[name_start..name_end]) {
            i += 1;
            continue;
        }
        // 값: 공백·따옴표 하나를 건너뛴 뒤 공백·따옴표·쉼표 전까지
        let mut v = i + 1;
        while v < bytes.len() && bytes[v] == b' ' {
            v += 1;
        }
        let quote = if v < bytes.len() && matches!(bytes[v], b'"' | b'\'') {
            v += 1;
            Some(bytes[v - 1])
        } else {
            None
        };
        let mut e = v;
        while e < bytes.len() {
            let b = bytes[e];
            let stop = match quote {
                Some(q) => b == q,
                None => {
                    b.is_ascii_whitespace() || matches!(b, b',' | b';' | b'"' | b'\'' | b'}' | b')')
                }
            };
            if stop {
                break;
            }
            e += 1;
        }
        let value = &text[v..e];
        let plain = !value.starts_with("[masked:")
            && value.len() >= 8
            && value.chars().all(|c| !c.is_whitespace());
        if plain {
            out.push_str(&text[last..v]);
            out.push_str("[masked:secret-value]");
            last = e;
        }
        i = e.max(i + 1);
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(text: &str) -> String {
        mask_text(text, &[]).0
    }

    #[test]
    fn known_secrets_are_replaced_wherever_they_appear() {
        let token = "a".repeat(64);
        let (out, changed) = mask_text(&format!("token is {token}."), std::slice::from_ref(&token));
        assert!(changed);
        assert_eq!(out, "token is [masked:known-secret].");
        // 짧은 값은 무시합니다.
        assert!(!mask_text("abc", &["abc".into()]).1);
    }

    #[test]
    fn provider_key_shapes_are_masked_but_digests_are_not() {
        assert_eq!(
            m("key sk-ant-api03-abcdefghijklmnopqrstuv end"),
            "key [masked:api-key] end"
        );
        assert_eq!(
            m("ghp_0123456789abcdefghij0123456789abcdef"),
            "[masked:github-token]"
        );
        assert_eq!(m("AKIAABCDEFGHIJKLMNOP"), "[masked:aws-key]");
        // 짧거나 단어 중간인 것은 그대로
        assert_eq!(m("task-sk-1 and risk-free"), "task-sk-1 and risk-free");
        let digest = format!("sha256:{}", "0f".repeat(32));
        assert_eq!(m(&digest), digest);
        let commit = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4";
        assert_eq!(m(commit), commit);
    }

    #[test]
    fn bearer_tokens_and_private_keys_are_masked() {
        assert_eq!(
            m("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig"),
            "Authorization: Bearer [masked:bearer-token]"
        );
        assert_eq!(m("Bearer short"), "Bearer short");
        let pem = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nafter";
        assert_eq!(m(pem), "before\n[masked:private-key]\nafter");
        let public = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----";
        assert_eq!(m(public), public);
    }

    #[test]
    fn secret_assignments_keep_the_name_and_hide_the_value() {
        assert_eq!(
            m("ANTHROPIC_API_KEY=abcd1234efgh5678 next"),
            "ANTHROPIC_API_KEY=[masked:secret-value] next"
        );
        assert_eq!(
            m(r#"{"password": "hunter2hunter2", "user": "kim"}"#),
            r#"{"password": "[masked:secret-value]", "user": "kim"}"#
        );
        assert_eq!(
            m("GITHUB_TOKEN: abcdefgh12345678"),
            "GITHUB_TOKEN: [masked:secret-value]"
        );
        // 비밀 이름이 아니거나 값이 짧으면 그대로
        assert_eq!(
            m("tokens=12 total_tokens: 1234"),
            "tokens=12 total_tokens: 1234"
        );
        assert_eq!(m("password=short"), "password=short");
        assert_eq!(m("taskRevision: 12345678"), "taskRevision: 12345678");
    }

    #[test]
    fn json_strings_are_masked_and_keys_kept() {
        let mut v = json!({"text": "use sk-proj-ABCDEFGHIJKLMNOPQRSTUV", "nested": [{"token": "x"}, {"apiKey": "abcdefgh1234"}], "argsDigest": "sha256:abcdefabcdef", "n": 3});
        assert!(mask_value(&mut v, &[]));
        assert_eq!(v["text"], "use [masked:api-key]");
        assert_eq!(v["nested"][0]["token"], "x");
        assert_eq!(v["nested"][1]["apiKey"], "[masked:secret-value]");
        assert_eq!(v["argsDigest"], "sha256:abcdefabcdef");
        let mut clean = json!({"text": "hello"});
        assert!(!mask_value(&mut clean, &[]));
    }
}
