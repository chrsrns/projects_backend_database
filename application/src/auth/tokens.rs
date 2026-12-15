use chrono::{Duration, Utc};
use diesel::prelude::*;
use domain::models::{ApiToken, ApiTokenMinted, ApiTokenSummary, NewApiToken, NewApiTokenRequest};
use infrastructure::establish_connection;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::auth::me::{Credential, CredentialKind, CredentialLookup};
use crate::error::ApplicationError;

/// Long-lived by design: an unattended agent re-mints once a year instead of
/// holding a credential that never dies.
pub const API_TOKEN_TTL_DAYS: i64 = 365;

/// Digest stored for a token. The plaintext UUID is only ever returned once,
/// so the lookup key has to be a hash of the canonical hyphenated form.
pub fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn database_error(err: diesel::result::Error) -> ApplicationError {
    ApplicationError::Internal(format!("Database error - {}", err))
}

fn normalize_label(label: Option<String>) -> Result<Option<String>, ApplicationError> {
    let Some(raw) = label else {
        return Ok(None);
    };

    let trimmed = raw.trim();

    if trimmed.is_empty() {
        return Ok(None);
    }

    if trimmed.chars().count() > 255 {
        return Err(ApplicationError::BadRequest(
            "label must be 255 characters or fewer".to_string(),
        ));
    }

    Ok(Some(trimmed.to_string()))
}

pub fn mint(
    owner_id: i32,
    request: NewApiTokenRequest,
) -> Result<ApiTokenMinted, ApplicationError> {
    use domain::schema::api_tokens;

    let label = normalize_label(request.label)?;
    let token = Uuid::new_v4().to_string();

    // One clock read: `expires_at` is derived from `created_at`, never from a
    // second `now()` that could drift past it.
    let created_at = Utc::now().naive_utc();
    let expires_at = created_at + Duration::days(API_TOKEN_TTL_DAYS);

    let new_token = NewApiToken {
        id: Uuid::now_v7(),
        token_hash: hash_token(&token),
        user_id: owner_id,
        label: label.clone(),
        created_at,
        expires_at,
    };

    let stored: ApiToken = diesel::insert_into(api_tokens::table)
        .values(&new_token)
        .get_result(&mut establish_connection())
        .map_err(database_error)?;

    Ok(ApiTokenMinted {
        id: stored.id,
        token,
        label: stored.label,
        created_at: stored.created_at,
        expires_at: stored.expires_at,
    })
}

pub fn list(owner_id: i32) -> Result<Vec<ApiTokenSummary>, ApplicationError> {
    use domain::schema::api_tokens::dsl as tokens;

    let rows: Vec<ApiToken> = tokens::api_tokens
        .filter(tokens::user_id.eq(owner_id))
        .order((tokens::created_at.desc(), tokens::id.desc()))
        .load(&mut establish_connection())
        .map_err(database_error)?;

    Ok(rows
        .into_iter()
        .map(|row| ApiTokenSummary {
            id: row.id,
            label: row.label,
            created_at: row.created_at,
            expires_at: row.expires_at,
            last_used_at: row.last_used_at,
            revoked_at: row.revoked_at,
        })
        .collect())
}

/// Revokes one of the caller's tokens. An already-revoked row is a no-op, so
/// a repeated revoke cannot rewrite `revoked_at`.
pub fn revoke(owner_id: i32, token_id: Uuid) -> Result<(), ApplicationError> {
    use domain::schema::api_tokens::dsl as tokens;

    let existing: Option<ApiToken> = tokens::api_tokens
        .filter(tokens::id.eq(token_id))
        .filter(tokens::user_id.eq(owner_id))
        .first(&mut establish_connection())
        .optional()
        .map_err(database_error)?;

    let Some(row) = existing else {
        return Err(ApplicationError::NotFound("Token not found".to_string()));
    };

    if row.revoked_at.is_some() {
        return Ok(());
    }

    revoke_by_id(token_id)
}

/// Revokes a token that the caller has already proven they hold. Used by
/// logout, where the credential itself is the authorization.
pub fn revoke_by_id(token_id: Uuid) -> Result<(), ApplicationError> {
    diesel::sql_query(
        "UPDATE api_tokens SET revoked_at = now() AT TIME ZONE 'UTC' WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind::<diesel::sql_types::Uuid, _>(token_id)
    .execute(&mut establish_connection())
    .map_err(database_error)?;

    Ok(())
}

/// Resolves a bearer against the token table. Only the digest is compared, so
/// the plaintext never has to exist outside the mint response.
pub fn resolve_api_token(token: Uuid) -> CredentialLookup {
    use domain::schema::api_tokens::dsl as tokens;

    let digest = hash_token(&token.to_string());

    let found: Result<Option<(Uuid, i32)>, diesel::result::Error> = tokens::api_tokens
        .filter(tokens::token_hash.eq(&digest))
        .filter(tokens::revoked_at.is_null())
        .filter(tokens::expires_at.gt(Utc::now().naive_utc()))
        .select((tokens::id, tokens::user_id))
        .first(&mut establish_connection())
        .optional();

    match found {
        Ok(Some((token_id, user_id))) => {
            refresh_last_used(token_id);

            CredentialLookup::Resolved(Credential {
                user_id,
                kind: CredentialKind::ApiToken,
                credential_id: token_id,
            })
        }
        Ok(None) => CredentialLookup::Absent,
        Err(_) => CredentialLookup::Failed,
    }
}

/// Records use at most once per hour per token. The condition lives in the
/// statement, so concurrent first uses cannot both write, and a failure here
/// is logged rather than failing the request the credential already passed.
fn refresh_last_used(token_id: Uuid) {
    let result = diesel::sql_query(
        "UPDATE api_tokens SET last_used_at = now() AT TIME ZONE 'UTC' \
         WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() AT TIME ZONE 'UTC' - interval '1 hour')",
    )
    .bind::<diesel::sql_types::Uuid, _>(token_id)
    .execute(&mut establish_connection());

    if let Err(err) = result {
        log::warn!("Failed to refresh api token last_used_at: {}", err);
    }
}

fn user_id_by_email(email: &str) -> Result<i32, ApplicationError> {
    use domain::schema::users::dsl as users;

    users::users
        .filter(users::email.eq(email))
        .select(users::id)
        .first::<i32>(&mut establish_connection())
        .optional()
        .map_err(database_error)?
        .ok_or_else(|| ApplicationError::NotFound(format!("No user with email {}", email)))
}

pub fn mint_for_email(
    email: &str,
    label: Option<String>,
) -> Result<ApiTokenMinted, ApplicationError> {
    mint(user_id_by_email(email)?, NewApiTokenRequest { label })
}

pub fn list_for_email(email: &str) -> Result<Vec<ApiTokenSummary>, ApplicationError> {
    list(user_id_by_email(email)?)
}

pub fn revoke_for_email(email: &str, token_id: Uuid) -> Result<(), ApplicationError> {
    revoke(user_id_by_email(email)?, token_id)
}
