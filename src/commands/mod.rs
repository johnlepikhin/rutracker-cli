//! CLI subcommand implementations.

pub mod api;
pub mod completions;
pub mod config;
pub mod decode_magnet;
pub mod download;
pub mod magnet;
pub mod open;
pub mod search;
pub mod status;
pub mod topic;

use anyhow::Result;
use rutracker_api::Error as ApiError;

/// Exit codes used throughout the CLI.
pub const EXIT_OK: i32 = 0;
pub const EXIT_GENERIC: i32 = 1;
pub const EXIT_NOT_FOUND: i32 = 2;
pub const EXIT_AUTH: i32 = 3;
pub const EXIT_INVALID_ARG: i32 = 4;

/// Map a high-level result into a process exit code, printing the error to
/// stderr when it fails.
pub fn exit_code_from(result: Result<()>) -> i32 {
    match result {
        Ok(()) => EXIT_OK,
        Err(err) => {
            for cause in err.chain() {
                if let Some(api_err) = cause.downcast_ref::<ApiError>() {
                    let (msg, code) = render_api_error(api_err, &err);
                    eprintln!("error: {msg}");
                    return code;
                }
            }
            if err.downcast_ref::<NotFound>().is_some() {
                eprintln!("error: {err:#}");
                return EXIT_NOT_FOUND;
            }
            eprintln!("error: {err:#}");
            EXIT_GENERIC
        }
    }
}

/// Map a library error to an actionable, user-visible message and an exit
/// code. Falls back to the original anyhow chain when the library variant
/// isn't recognised.
fn render_api_error(api_err: &ApiError, full: &anyhow::Error) -> (String, i32) {
    match api_err {
        ApiError::RateLimited | ApiError::Server(429) => (
            "rutracker rate limit hit — wait a minute and retry, or reduce --limit".to_string(),
            EXIT_GENERIC,
        ),
        ApiError::NotAuthenticated => (
            "not authenticated — run `rutracker-cli config init` to set credentials, \
             or check that your account is still active"
                .to_string(),
            EXIT_AUTH,
        ),
        ApiError::Authorization(detail) => (
            format!(
                "login rejected by rutracker ({detail}). Check username/password \
                 (`config show` to inspect, `config init` to update)"
            ),
            EXIT_AUTH,
        ),
        ApiError::Http(_) => {
            let hint = classify_http_error(api_err);
            (format!("network error: {hint} ({full:#})"), EXIT_GENERIC)
        }
        ApiError::Parse { location, detail } => (
            format!(
                "parser error at {location} ({detail}). \
                 rutracker layout may have changed — try updating rutracker-api"
            ),
            EXIT_GENERIC,
        ),
        ApiError::InvalidArgument(detail) => {
            (format!("invalid argument: {detail}"), EXIT_INVALID_ARG)
        }
        ApiError::Server(status) => (
            format!("rutracker returned HTTP {status} — try again later"),
            EXIT_GENERIC,
        ),
        // Fallback for non_exhaustive variants we don't specialise.
        _ => (format!("{full:#}"), EXIT_GENERIC),
    }
}

/// Walk the error chain looking for a `reqwest::Error` and classify the
/// failure mode for a user-readable hint. We keep a string-based fallback so
/// non-reqwest transports (or future library variants) still produce
/// reasonable text instead of a generic "transport error".
fn classify_http_error(api_err: &ApiError) -> &'static str {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(api_err);
    while let Some(err) = source {
        if let Some(req) = err.downcast_ref::<reqwest::Error>() {
            if req.is_timeout() {
                return "timed out — check your network/VPN; rutracker may be blocked from your region";
            }
            if req.is_connect() {
                return "could not reach rutracker — check your network/VPN/proxy settings";
            }
            if req.is_request() {
                return "request failed before sending — check the configured URL/proxy";
            }
            // Fall through to string-based detection below.
            break;
        }
        source = err.source();
    }
    // String-based fallback (e.g. when reqwest is wrapped by a different
    // transport or downcast fails across crate boundaries).
    let detail = format!("{api_err}").to_ascii_lowercase();
    if detail.contains("timed out") || detail.contains("timeout") {
        "timed out — check your network/VPN; rutracker may be blocked from your region"
    } else if detail.contains("dns") || detail.contains("resolve") {
        "DNS resolution failed — check your network/VPN/DNS settings"
    } else if detail.contains("connect") || detail.contains("unreachable") {
        "could not reach rutracker — check your network/VPN/proxy settings"
    } else {
        "transport error — check your network/VPN/proxy settings"
    }
}

/// Sentinel error type — used by commands that want to signal "logical
/// not-found" without producing a user-visible message of their own.
#[derive(Debug)]
pub struct NotFound(pub &'static str);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for NotFound {}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(err: ApiError) -> anyhow::Error {
        anyhow::anyhow!(err)
    }

    #[test]
    fn rate_limited_emits_actionable_hint() {
        let (msg, code) = render_api_error(&ApiError::RateLimited, &build(ApiError::RateLimited));
        assert!(msg.contains("rate limit"), "msg = {msg}");
        assert_eq!(code, EXIT_GENERIC);
    }

    #[test]
    fn not_authenticated_uses_auth_exit_code() {
        let (msg, code) = render_api_error(
            &ApiError::NotAuthenticated,
            &build(ApiError::NotAuthenticated),
        );
        assert!(msg.contains("config init"), "msg = {msg}");
        assert_eq!(code, EXIT_AUTH);
    }

    #[test]
    fn invalid_argument_uses_arg_exit_code() {
        let (_msg, code) = render_api_error(
            &ApiError::InvalidArgument("bad".into()),
            &build(ApiError::InvalidArgument("bad".into())),
        );
        assert_eq!(code, EXIT_INVALID_ARG);
    }

    #[test]
    fn server_429_treated_as_rate_limited() {
        let (msg, _) = render_api_error(&ApiError::Server(429), &build(ApiError::Server(429)));
        assert!(msg.contains("rate limit"), "msg = {msg}");
    }

    #[test]
    fn authorization_returns_auth_code() {
        let err = ApiError::Authorization("captcha".into());
        let (msg, code) = render_api_error(
            &err,
            &build(ApiError::Authorization("captcha".into())),
        );
        assert!(msg.contains("captcha"), "msg = {msg}");
        assert_eq!(code, EXIT_AUTH);
    }

    #[test]
    fn server_500_falls_through_to_generic_message() {
        let (msg, code) =
            render_api_error(&ApiError::Server(500), &build(ApiError::Server(500)));
        assert!(msg.contains("HTTP 500"), "msg = {msg}");
        assert_eq!(code, EXIT_GENERIC);
    }

    #[test]
    fn classify_http_string_fallback_timeout() {
        // Construct an ApiError::Http whose underlying source isn't a
        // reqwest::Error, so the structured branch fails and the string
        // fallback in `classify_http_error` must classify "timed out".
        let inner: Box<dyn std::error::Error + Send + Sync> =
            Box::<dyn std::error::Error + Send + Sync>::from("operation timed out");
        let api_err = ApiError::Http(inner);
        let hint = classify_http_error(&api_err);
        assert!(hint.contains("timed out"), "hint = {hint}");
    }

    #[test]
    fn classify_http_string_fallback_dns() {
        let inner: Box<dyn std::error::Error + Send + Sync> =
            Box::<dyn std::error::Error + Send + Sync>::from("could not resolve host");
        let api_err = ApiError::Http(inner);
        let hint = classify_http_error(&api_err);
        assert!(hint.contains("DNS"), "hint = {hint}");
    }

    #[test]
    fn classify_http_unknown_returns_generic_transport() {
        let inner: Box<dyn std::error::Error + Send + Sync> =
            Box::<dyn std::error::Error + Send + Sync>::from("kaboom");
        let api_err = ApiError::Http(inner);
        let hint = classify_http_error(&api_err);
        assert!(hint.contains("transport"), "hint = {hint}");
    }
}
