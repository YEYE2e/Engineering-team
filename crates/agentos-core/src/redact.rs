use regex::Regex;
use std::sync::OnceLock;

/// Redacts common secret and PII patterns (API keys, Bearer/Basic tokens, JWTs, PEM blocks, emails)
/// from logs and persisted text.
pub fn redact_secrets(input: &str) -> String {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
                    .expect("valid regex"),
                "[REDACTED_PRIVATE_KEY]",
            ),
            (
                Regex::new(r"(?i)((?:Bearer|Basic)\s+)[A-Za-z0-9\-._~+/]+=*").expect("valid regex"),
                "${1}[REDACTED]",
            ),
            (
                Regex::new(r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}")
                    .expect("valid regex"),
                "[REDACTED_JWT]",
            ),
            (
                Regex::new(r"\bsk-[A-Za-z0-9_\-]{12,}").expect("valid regex"),
                "sk-[REDACTED]",
            ),
            (
                Regex::new(r"\bAIza[0-9A-Za-z\-_]{20,}").expect("valid regex"),
                "AIza[REDACTED]",
            ),
            (
                Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{20,})")
                    .expect("valid regex"),
                "gh_[REDACTED]",
            ),
            (
                Regex::new(r"\bxox[baprs]-[A-Za-z0-9\-]{10,}").expect("valid regex"),
                "xox-[REDACTED]",
            ),
            (
                Regex::new(
                    r#"(?i)("(?:api_?key|access_?token|refresh_?token|token|secret|password|authorization)"\s*:\s*")[^"]{4,}(")"#,
                )
                .expect("valid regex"),
                "${1}[REDACTED]${2}",
            ),
            (
                Regex::new(r#"(?i)((?:api_?key|access_?token|token|secret|password)\s*[=:]\s*["']?)[^\s"',}]{6,}"#)
                    .expect("valid regex"),
                "${1}[REDACTED]",
            ),
            (
                Regex::new(r"\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}\b")
                    .expect("valid regex"),
                "[REDACTED_EMAIL]",
            ),
        ]
    });

    let mut out = input.to_string();
    for (re, replacement) in patterns {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_keys_jwts_and_emails() {
        let raw = concat!(
            "Authorization: Bearer abcDEF123456.xyz ",
            "api_key=mysecretvalue123 sk-test1234567890abcdef ",
            "github_pat_1234567890abcdefghij1234 ",
            "{\"token\": \"supersecret999\"} ",
            "user@example.com ",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"
        );
        let clean = redact_secrets(raw);
        assert!(!clean.contains("abcDEF123456"));
        assert!(!clean.contains("mysecretvalue123"));
        assert!(!clean.contains("test1234567890abcdef"));
        assert!(!clean.contains("1234567890abcdefghij"));
        assert!(!clean.contains("supersecret999"));
        assert!(!clean.contains("user@example.com"));
        assert!(!clean.contains("dozjgNryP4J3jVmNHl0w5N"));
        assert!(clean.contains("[REDACTED]"));
        assert!(clean.contains("[REDACTED_EMAIL]"));
        assert!(clean.contains("[REDACTED_JWT]"));
    }
}
