use diesel::prelude::*;
use infrastructure::establish_connection;
use uuid::Uuid;

use crate::auth::me::CredentialKind;
use crate::auth::tokens;
use crate::error::ApplicationError;

/// Terminates the credential the caller presented, and nothing else: a login
/// session deletes its row, an API token is revoked. A browser logout must
/// never kill unattended automation, and revoking a token must never log a
/// human out.
pub fn logout(kind: CredentialKind, credential_id: Uuid) -> Result<(), ApplicationError> {
    match kind {
        CredentialKind::Session => delete_session(credential_id),
        CredentialKind::ApiToken => tokens::revoke_by_id(credential_id),
    }
}

fn delete_session(session_id_value: Uuid) -> Result<(), ApplicationError> {
    use domain::schema::sessions::dsl::*;

    match diesel::delete(sessions.filter(id.eq(session_id_value)))
        .execute(&mut establish_connection())
    {
        Ok(count) => {
            if count == 0 {
                Err(ApplicationError::Unauthorized)
            } else {
                Ok(())
            }
        }
        Err(err) => Err(ApplicationError::Internal(format!(
            "Database error - {}",
            err
        ))),
    }
}
