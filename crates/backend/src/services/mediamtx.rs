// crates/backend/src/services/mediamtx.rs
//! MediaMTX integration: path naming, JWT minting, HTTP API client.
//! Pure helpers live here; the trait + production impl land in later tasks.

use uuid::Uuid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PathParseError {
    #[error("path missing 'aula/' prefix: {0}")]
    MissingPrefix(String),
    #[error("path has wrong number of segments: {0}")]
    WrongShape(String),
    #[error("invalid uuid in path segment {0}: {1}")]
    InvalidUuid(usize, String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedPath {
    pub tenant_id: Uuid,
    pub course_id: Uuid,
    pub session_id: Uuid,
    pub is_screen: bool,
}

const PATH_PREFIX: &str = "aula";

pub fn path_for_session(tenant_id: Uuid, course_id: Uuid, session_id: Uuid) -> String {
    format!(
        "{PATH_PREFIX}/{}/{}/{}",
        tenant_id.simple(),
        course_id.simple(),
        session_id.simple(),
    )
}

pub fn screen_path_for_session(tenant_id: Uuid, course_id: Uuid, session_id: Uuid) -> String {
    format!("{}/screen", path_for_session(tenant_id, course_id, session_id))
}

pub fn parse_path(path: &str) -> Result<ParsedPath, PathParseError> {
    let segs: Vec<&str> = path.split('/').collect();
    if segs.is_empty() || segs[0] != PATH_PREFIX {
        return Err(PathParseError::MissingPrefix(path.to_string()));
    }
    let (is_screen, body) = match segs.len() {
        4 => (false, &segs[1..4]),
        5 if segs[4] == "screen" => (true, &segs[1..4]),
        _ => return Err(PathParseError::WrongShape(path.to_string())),
    };
    let parse = |i: usize, s: &str| -> Result<Uuid, PathParseError> {
        Uuid::parse_str(s).map_err(|_| PathParseError::InvalidUuid(i, s.to_string()))
    };
    Ok(ParsedPath {
        tenant_id: parse(1, body[0])?,
        course_id: parse(2, body[1])?,
        session_id: parse(3, body[2])?,
        is_screen,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Uuid { Uuid::parse_str("9c2f4a8e-7b13-4f7c-91d2-b6a8e5c0d3e1").unwrap() }
    fn c() -> Uuid { Uuid::parse_str("4f1a2c8b-9d6e-4a7f-8c5b-3d2e1f9a0c8e").unwrap() }
    fn s() -> Uuid { Uuid::parse_str("a1b2c3d4-e5f6-4789-abcd-ef0123456789").unwrap() }

    #[test]
    fn path_for_session_uses_simple_uuids_with_aula_prefix() {
        let path = path_for_session(t(), c(), s());
        assert_eq!(
            path,
            "aula/9c2f4a8e7b134f7c91d2b6a8e5c0d3e1/4f1a2c8b9d6e4a7f8c5b3d2e1f9a0c8e/a1b2c3d4e5f64789abcdef0123456789"
        );
    }

    #[test]
    fn screen_path_appends_slash_screen() {
        let main = path_for_session(t(), c(), s());
        let screen = screen_path_for_session(t(), c(), s());
        assert_eq!(screen, format!("{main}/screen"));
    }

    #[test]
    fn parse_path_round_trips_main() {
        let path = path_for_session(t(), c(), s());
        let parsed = parse_path(&path).unwrap();
        assert_eq!(parsed, ParsedPath { tenant_id: t(), course_id: c(), session_id: s(), is_screen: false });
    }

    #[test]
    fn parse_path_round_trips_screen() {
        let path = screen_path_for_session(t(), c(), s());
        let parsed = parse_path(&path).unwrap();
        assert_eq!(parsed, ParsedPath { tenant_id: t(), course_id: c(), session_id: s(), is_screen: true });
    }

    #[test]
    fn parse_path_rejects_missing_prefix() {
        let err = parse_path("foo/bar/baz/qux").unwrap_err();
        assert!(matches!(err, PathParseError::MissingPrefix(_)));
    }

    #[test]
    fn parse_path_rejects_wrong_shape() {
        let err = parse_path("aula/foo/bar").unwrap_err();
        assert!(matches!(err, PathParseError::WrongShape(_)));
    }

    #[test]
    fn parse_path_rejects_bad_uuid() {
        let err = parse_path("aula/notauuid/notauuid/notauuid").unwrap_err();
        assert!(matches!(err, PathParseError::InvalidUuid(_, _)));
    }
}
