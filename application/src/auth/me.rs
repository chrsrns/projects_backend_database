use diesel::prelude::*;
use domain::models::User;
use infrastructure::establish_connection;
use uuid::Uuid;

use crate::error::ApplicationError;

/// Outcome of looking a session token up in the `sessions` table.
///
/// The states are deliberately distinct. `Absent` means the token names no
/// unexpired session and is a normal answer. `Failed` means the lookup
/// itself could not run, and must never be read as absence: downgrading a
/// database error to "no session" would silently serve anonymous content in
/// place of an authorized read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLookup {
    Resolved(i32),
    Absent,
    Failed,
}

/// Classifies a session lookup result. Pure, so the failure branch is
/// testable without a database or an HTTP request.
pub fn classify_session_lookup(
    result: Result<Option<i32>, diesel::result::Error>,
) -> SessionLookup {
    match result {
        Ok(Some(user_id)) => SessionLookup::Resolved(user_id),
        Ok(None) => SessionLookup::Absent,
        Err(_) => SessionLookup::Failed,
    }
}

pub fn resolve_session(session_id: Uuid) -> SessionLookup {
    classify_session_lookup(resolve_session_user_id(session_id))
}

/// Which kind of bearer authenticated a request. The distinction exists so a
/// logout can terminate exactly the credential that was presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    Session,
    ApiToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credential {
    pub user_id: i32,
    pub kind: CredentialKind,
    pub credential_id: Uuid,
}

/// Outcome of resolving a bearer across both credential tables.
///
/// Same trichotomy as [`SessionLookup`], widened to carry which credential
/// matched. `Failed` keeps its meaning: the lookup could not run, which is
/// never the same answer as "no such credential".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialLookup {
    Resolved(Credential),
    Absent,
    Failed,
}

/// Resolves a bearer: login sessions first, API tokens only when the session
/// lookup came back empty. A failed session lookup short-circuits to `Failed`
/// rather than falling through to the token table.
pub fn resolve_credential(token: Uuid) -> CredentialLookup {
    match resolve_session_user_id(token) {
        Ok(Some(user_id)) => CredentialLookup::Resolved(Credential {
            user_id,
            kind: CredentialKind::Session,
            credential_id: token,
        }),
        Ok(None) => crate::auth::tokens::resolve_api_token(token),
        Err(_) => CredentialLookup::Failed,
    }
}

pub fn resolve_session_user_id(session_id: Uuid) -> Result<Option<i32>, diesel::result::Error> {
    use domain::schema::sessions::dsl::*;

    sessions
        .select(user_id)
        .filter(id.eq(session_id))
        .filter(expires_at.gt(chrono::Utc::now().naive_utc()))
        .first::<i32>(&mut establish_connection())
        .optional()
}

pub fn me(user_id_value: i32) -> Result<User, ApplicationError> {
    use domain::schema::users::dsl::*;

    let user: User = match users
        .find(user_id_value)
        .first::<User>(&mut establish_connection())
    {
        Ok(u) => u,
        Err(_) => return Err(ApplicationError::Unauthorized),
    };

    Ok(user)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_session_lookup_resolves_a_user() {
        assert_eq!(
            classify_session_lookup(Ok(Some(7))),
            SessionLookup::Resolved(7)
        );
    }

    #[test]
    fn classify_session_lookup_treats_a_missing_row_as_absent() {
        assert_eq!(classify_session_lookup(Ok(None)), SessionLookup::Absent);
    }

    #[test]
    fn classify_session_lookup_never_reports_a_lookup_error_as_absent() {
        assert_eq!(
            classify_session_lookup(Err(diesel::result::Error::NotFound)),
            SessionLookup::Failed
        );
        assert_eq!(
            classify_session_lookup(Err(diesel::result::Error::RollbackTransaction)),
            SessionLookup::Failed
        );
    }
}
