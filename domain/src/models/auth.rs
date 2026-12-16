use crate::schema::{api_tokens, sessions, users};
use chrono::NaiveDateTime;
use diesel::prelude::*;
use rocket::serde::{Deserialize, Serialize};
use std::cmp::{Eq, Ord, PartialEq, PartialOrd};
use utoipa::ToSchema;
use uuid::Uuid;

// ==================== Auth ====================

#[derive(Queryable, Serialize, ToSchema, Ord, Eq, PartialEq, PartialOrd)]
pub struct User {
    pub id: i32,
    pub email: String,
    #[serde(skip_serializing)]
    #[schema(ignore)]
    pub password_hash: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Insertable, Deserialize, ToSchema)]
#[serde(crate = "rocket::serde")]
#[diesel(table_name = users)]
pub struct NewUser {
    pub email: String,
    pub password_hash: String,
}

#[derive(Queryable, Serialize, ToSchema, Ord, Eq, PartialEq, PartialOrd)]
pub struct Session {
    pub id: Uuid,
    pub user_id: i32,
    pub expires_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Insertable, Deserialize, ToSchema)]
#[serde(crate = "rocket::serde")]
#[diesel(table_name = sessions)]
pub struct NewSession {
    pub user_id: i32,
    pub expires_at: NaiveDateTime,
}

#[derive(Deserialize, ToSchema)]
#[serde(crate = "rocket::serde")]
pub struct AuthRegisterRequest {
    pub email: String,
    pub password: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(crate = "rocket::serde")]
pub struct AuthLoginRequest {
    pub email: String,
    pub password: String,
}

// ==================== API tokens ====================

/// Stored row for a long-lived API token. `token_hash` is the only form of
/// the credential kept at rest, and the model deliberately does not derive
/// `Serialize` so it can never reach a response body.
#[derive(Queryable)]
pub struct ApiToken {
    pub id: Uuid,
    pub token_hash: String,
    pub user_id: i32,
    pub label: Option<String>,
    pub created_at: NaiveDateTime,
    pub expires_at: NaiveDateTime,
    pub last_used_at: Option<NaiveDateTime>,
    pub revoked_at: Option<NaiveDateTime>,
}

#[derive(Insertable)]
#[diesel(table_name = api_tokens)]
pub struct NewApiToken {
    pub id: Uuid,
    pub token_hash: String,
    pub user_id: i32,
    pub label: Option<String>,
    pub created_at: NaiveDateTime,
    pub expires_at: NaiveDateTime,
}

/// Mint body. Unknown keys are rejected rather than ignored, so a caller
/// that believes it can set its own expiry gets an error instead of a
/// silently different token.
#[derive(Deserialize, ToSchema)]
#[serde(crate = "rocket::serde", deny_unknown_fields)]
pub struct NewApiTokenRequest {
    pub label: Option<String>,
}

/// Mint response: the only place the plaintext ever appears.
#[derive(Serialize, ToSchema)]
#[serde(crate = "rocket::serde")]
pub struct ApiTokenMinted {
    pub id: Uuid,
    pub token: String,
    pub label: Option<String>,
    pub created_at: NaiveDateTime,
    pub expires_at: NaiveDateTime,
}

#[derive(Serialize, ToSchema)]
#[serde(crate = "rocket::serde")]
pub struct ApiTokenSummary {
    pub id: Uuid,
    pub label: Option<String>,
    pub created_at: NaiveDateTime,
    pub expires_at: NaiveDateTime,
    pub last_used_at: Option<NaiveDateTime>,
    pub revoked_at: Option<NaiveDateTime>,
}
