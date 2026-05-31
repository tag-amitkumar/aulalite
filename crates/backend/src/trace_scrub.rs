//! Span scrubber that redacts auth tokens from logged URIs.

use axum::http::{Request, Uri};
use tower_http::trace::MakeSpan;
use tracing::Span;

#[derive(Clone, Debug, Default)]
pub struct ScrubbingMakeSpan;

impl<B> MakeSpan<B> for ScrubbingMakeSpan {
    fn make_span(&mut self, request: &Request<B>) -> Span {
        let scrubbed = scrub_uri(request.uri());
        tracing::info_span!(
            "http_request",
            method = %request.method(),
            uri = %scrubbed,
        )
    }
}

pub fn scrub_uri(uri: &Uri) -> String {
    let path = uri.path();
    let Some(query) = uri.query() else {
        return path.to_string();
    };
    let parts: Vec<String> = query
        .split('&')
        .map(|pair| {
            let (key, _value) = pair.split_once('=').unwrap_or((pair, ""));
            let key_lc = key.to_ascii_lowercase();
            if matches!(key_lc.as_str(), "access_token" | "jwt" | "token" | "shared") {
                format!("{key}=[REDACTED]")
            } else {
                pair.to_string()
            }
        })
        .collect();
    format!("{path}?{}", parts.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_access_token_jwt_token_from_uri() {
        let uri = Uri::from_static("/v1/sessions/abc/join?access_token=secret&foo=1&jwt=AAA");
        assert_eq!(
            scrub_uri(&uri),
            "/v1/sessions/abc/join?access_token=[REDACTED]&foo=1&jwt=[REDACTED]"
        );
    }

    #[test]
    fn scrubs_shared_secret_from_uri() {
        let uri = Uri::from_static("/v1/mediamtx/auth/publish?shared=topsecret&path=x");
        assert_eq!(
            scrub_uri(&uri),
            "/v1/mediamtx/auth/publish?shared=[REDACTED]&path=x"
        );
    }

    #[test]
    fn preserves_path_when_no_query() {
        let uri = Uri::from_static("/v1/me");
        assert_eq!(scrub_uri(&uri), "/v1/me");
    }

    #[test]
    fn case_insensitive_key_match() {
        let uri = Uri::from_static("/x?Access_Token=foo");
        assert_eq!(scrub_uri(&uri), "/x?Access_Token=[REDACTED]");
    }
}
