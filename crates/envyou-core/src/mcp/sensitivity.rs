//! Local, name-based heuristic for flagging high-risk variable names in the
//! approval UI (spec §7). This never inspects a variable's **value** — only its
//! name — and it never sends anything anywhere; it is a pure, offline hint so
//! the approval dialog can warn harder for names that usually hold credentials.

/// Substrings that, when present in a variable name, mark it as likely-sensitive.
/// Deliberately conservative and name-only.
const SENSITIVE_MARKERS: &[&str] = &[
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "TOKEN",
    "PRIVATE",
    "API_KEY",
    "APIKEY",
    "ACCESS_KEY",
    "SECRET_KEY",
    "CLIENT_SECRET",
    "SERVICE_ROLE",
    "DATABASE_URL",
    "DB_URL",
    "DSN",
    "CREDENTIAL",
    "AUTH",
    "SESSION",
    "SIGNING",
    "CERT",
    "SSN",
    // A bare `KEY` catches the very common `STRIPE_KEY` / `OPENAI_KEY` /
    // `ENCRYPTION_KEY` shapes the anchored `*_KEY` markers above miss. It can
    // over-flag names like `MONKEY`, but this only strengthens a warning — it
    // never gates access — so a false positive is cheap and a miss is not.
    "KEY",
    // GitHub personal access tokens. Spelled out in full rather than a bare
    // `PAT`, which would also match `BASE_PATH` / `PATH`.
    "GITHUB_PAT",
    "GH_PAT",
    "JWT",
    "BEARER",
    "WEBHOOK",
    "SALT",
    "SEED",
    "MNEMONIC",
    "PIN",
    "OTP",
    "ENCRYPT",
];

/// Whether a variable name looks like it holds a credential/secret, by a simple
/// case-insensitive substring match. Used only to strengthen the approval
/// warning — enforcement is always the human's decision plus the never-share
/// list.
pub fn is_sensitive_name(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SENSITIVE_MARKERS.iter().any(|m| upper.contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_common_credential_names() {
        for k in [
            "STRIPE_SECRET",
            "db_password",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "DATABASE_URL",
            "MY_PRIVATE_KEY",
            "app_client_secret",
            "SUPABASE_SERVICE_ROLE_KEY",
        ] {
            assert!(is_sensitive_name(k), "expected {k} to be flagged sensitive");
        }
    }

    #[test]
    fn flags_credential_shapes_missing_from_anchored_markers() {
        // Names that the earlier `*_KEY`-anchored list let through even though
        // they clearly hold credentials (see MCP review finding).
        for k in [
            "STRIPE_KEY",
            "OPENAI_KEY",
            "ENCRYPTION_KEY",
            "GITHUB_PAT",
            "GH_PAT",
            "JWT",
            "APP_JWT",
            "SEED_PHRASE",
            "WALLET_MNEMONIC",
            "AWS_SESSION_TOKEN",
            "STRIPE_WEBHOOK_SECRET",
            "HMAC_SALT",
            "USER_PIN",
            "totp_otp",
            "BEARER_TOKEN",
        ] {
            assert!(is_sensitive_name(k), "expected {k} to be flagged sensitive");
        }
    }

    #[test]
    fn does_not_flag_obviously_public_names() {
        assert!(!is_sensitive_name("NODE_ENV"));
        assert!(!is_sensitive_name("PORT"));
        assert!(!is_sensitive_name("NEXT_PUBLIC_URL"));
        assert!(!is_sensitive_name("LOG_LEVEL"));
        // `_PAT` must not fire on `PATH`, the classic false-positive.
        assert!(!is_sensitive_name("PATH"));
        assert!(!is_sensitive_name("BASE_PATH"));
        assert!(!is_sensitive_name("HOSTNAME"));
        assert!(!is_sensitive_name("TIMEOUT"));
    }

    #[test]
    fn is_case_insensitive() {
        assert!(is_sensitive_name("stripe_secret"));
        assert!(is_sensitive_name("Api_Key"));
    }
}
