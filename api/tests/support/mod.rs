#![allow(dead_code)]
use api::realtime::Hub;
use diesel::pg::PgConnection;
use diesel::prelude::*;
use infrastructure::establish_dedicated_connection;
use rocket::http::{ContentType, Header, Status};
use rocket::local::blocking::Client;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static UNIQUE_EMAIL_COUNTER: AtomicU64 = AtomicU64::new(0);

pub mod proxy_mock;

pub fn unique_email(prefix: &str) -> String {
    let counter = UNIQUE_EMAIL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    format!("{}.{}.{}.{}@example.com", prefix, pid, nanos, counter)
}

pub fn resume_uuid(value: &Value) -> uuid::Uuid {
    value
        .as_str()
        .and_then(|s| s.parse::<uuid::Uuid>().ok())
        .expect("response field should be a UUID string")
}

pub fn auth_header(token: &str) -> Header<'static> {
    Header::new("Authorization", format!("Bearer {}", token))
}

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user_id: i32,
    pub email: String,
    pub token: String,
}

pub fn register_and_login(client: &Client, email_prefix: &str) -> AuthContext {
    let email = unique_email(email_prefix);

    let register_payload = serde_json::json!({
        "email": email,
        "password": "test-password"
    });

    let register_response = client
        .post("/api/auth/register")
        .header(ContentType::JSON)
        .body(register_payload.to_string())
        .dispatch();

    assert_eq!(
        register_response.status(),
        Status::Created,
        "register should succeed"
    );

    let register_body = register_response.into_string().expect("register body");
    let register_json: Value = serde_json::from_str(&register_body).expect("valid json");
    let user_id = register_json["body"]["id"].as_i64().expect("user id") as i32;
    let registered_email = register_json["body"]["email"]
        .as_str()
        .expect("email")
        .to_string();

    let login_payload = serde_json::json!({
        "email": registered_email,
        "password": "test-password"
    });

    let login_response = client
        .post("/api/auth/login")
        .header(ContentType::JSON)
        .body(login_payload.to_string())
        .dispatch();

    assert_eq!(login_response.status(), Status::Ok, "login should succeed");

    let login_body = login_response.into_string().expect("login body");
    let login_json: Value = serde_json::from_str(&login_body).expect("valid json");

    let token = login_json["body"]["token"]
        .as_str()
        .expect("token")
        .to_string();

    AuthContext {
        user_id,
        email: registered_email,
        token,
    }
}

/// Mints an additional session for an already-registered user. Lets a test
/// keep one usable bearer while another session of the same user is expired
/// or deleted, which is what the token-optional read cases need.
pub fn login_session(client: &Client, email: &str) -> String {
    let login_payload = serde_json::json!({
        "email": email,
        "password": "test-password"
    });

    let login_response = client
        .post("/api/auth/login")
        .header(ContentType::JSON)
        .body(login_payload.to_string())
        .dispatch();

    assert_eq!(
        login_response.status(),
        Status::Ok,
        "second login should succeed"
    );

    let login_body = login_response.into_string().expect("login body");
    let login_json: Value = serde_json::from_str(&login_body).expect("valid json");

    login_json["body"]["token"]
        .as_str()
        .expect("token")
        .to_string()
}

/// Mints an API token for the caller of `auth` and returns its id and the
/// plaintext, which the server only ever reveals in this response.
pub fn mint_token(
    client: &Client,
    auth: Header<'static>,
    label: Option<&str>,
) -> (uuid::Uuid, String) {
    let payload = match label {
        Some(label) => serde_json::json!({ "label": label }),
        None => serde_json::json!({}),
    };

    let response = client
        .post("/api/auth/tokens")
        .header(auth)
        .header(ContentType::JSON)
        .body(payload.to_string())
        .dispatch();

    assert_eq!(response.status(), Status::Created, "mint should succeed");

    let body = response.into_string().expect("mint body");
    let json: Value = serde_json::from_str(&body).expect("valid json");

    let id = resume_uuid(&json["body"]["id"]);
    let token = json["body"]["token"].as_str().expect("token").to_string();

    (id, token)
}

pub struct Fixture {
    client: Client,
    pub(crate) hub: Hub,
    created_resume_ids: Vec<uuid::Uuid>,
    created_user_ids: Vec<i32>,
    created_session_ids: Vec<String>,
    auth_token: String,
    lock_key: i64,
    lock_connection: PgConnection,
}

impl Fixture {
    pub fn new(lock_key: i64) -> Self {
        infrastructure::run_migrations_once().expect("run pending migrations");

        let mut lock_connection =
            establish_dedicated_connection().expect("dedicated advisory-lock connection");
        diesel::sql_query(format!("SELECT pg_advisory_lock({})", lock_key))
            .execute(&mut lock_connection)
            .expect("acquire advisory lock");

        let hub = Hub::new();
        let rocket = api::build_rocket_with_hub(
            hub.clone(),
            shared::node_config::NodeConfig { port: 53421 },
        );
        let client = Client::tracked(rocket).expect("valid rocket instance");

        let auth_ctx = register_and_login(&client, "realtime.tests");
        let auth_token = auth_ctx.token;
        let created_user_ids = vec![auth_ctx.user_id];
        let created_session_ids = vec![auth_token.clone()];

        Fixture {
            client,
            hub,
            created_resume_ids: Vec::new(),
            created_user_ids,
            created_session_ids,
            auth_token,
            lock_key,
            lock_connection,
        }
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn user_id(&self) -> i32 {
        self.created_user_ids[0]
    }

    pub fn auth_header(&self) -> Header<'static> {
        Header::new("Authorization", format!("Bearer {}", self.auth_token))
    }

    pub fn track_resume_id(&mut self, id: uuid::Uuid) {
        self.created_resume_ids.push(id);
    }

    pub fn track_user_id(&mut self, id: i32) {
        self.created_user_ids.push(id);
    }

    pub fn track_session_id(&mut self, id: String) {
        self.created_session_ids.push(id);
    }

    pub fn untrack_resume_id(&mut self, id: uuid::Uuid) {
        self.created_resume_ids.retain(|&existing| existing != id);
    }

    /// Backdates a session's `expires_at` so its bearer stops resolving,
    /// while leaving the row in place. Deliberately not a logout: logout
    /// deletes the row and the client treats the two cases differently.
    pub fn expire_session(&mut self, token: &str) {
        let session_uuid = token
            .parse::<uuid::Uuid>()
            .expect("session token should be a UUID");

        let affected = diesel::sql_query(
            "UPDATE sessions SET expires_at = now() AT TIME ZONE 'UTC' - interval '1 hour' WHERE id = $1",
        )
        .bind::<diesel::sql_types::Uuid, _>(session_uuid)
        .execute(&mut self.lock_connection)
        .expect("expire session");

        assert_eq!(affected, 1, "exactly one session row should be expired");
    }

    /// Backdates an API token's `expires_at` so its bearer stops resolving,
    /// while leaving the row in place.
    pub fn expire_api_token(&mut self, id: uuid::Uuid) {
        let affected = diesel::sql_query(
            "UPDATE api_tokens SET expires_at = now() AT TIME ZONE 'UTC' - interval '1 hour' WHERE id = $1",
        )
        .bind::<diesel::sql_types::Uuid, _>(id)
        .execute(&mut self.lock_connection)
        .expect("expire api token");

        assert_eq!(affected, 1, "exactly one api token row should be expired");
    }

    /// Pushes `last_used_at` past the hourly refresh window so the next use
    /// has to rewrite it.
    pub fn backdate_last_used(&mut self, id: uuid::Uuid) {
        let affected = diesel::sql_query(
            "UPDATE api_tokens SET last_used_at = now() AT TIME ZONE 'UTC' - interval '2 hours' WHERE id = $1",
        )
        .bind::<diesel::sql_types::Uuid, _>(id)
        .execute(&mut self.lock_connection)
        .expect("backdate api token last_used_at");

        assert_eq!(affected, 1, "exactly one api token row should be backdated");
    }

    pub fn stored_token_hash(&mut self, id: uuid::Uuid) -> String {
        #[derive(diesel::QueryableByName)]
        struct TokenHashRow {
            #[diesel(sql_type = diesel::sql_types::Text)]
            token_hash: String,
        }

        let row: TokenHashRow =
            diesel::sql_query("SELECT token_hash FROM api_tokens WHERE id = $1")
                .bind::<diesel::sql_types::Uuid, _>(id)
                .get_result(&mut self.lock_connection)
                .expect("stored token hash");

        row.token_hash
    }

    pub fn stored_last_used_at(&mut self, id: uuid::Uuid) -> Option<chrono::NaiveDateTime> {
        #[derive(diesel::QueryableByName)]
        struct LastUsedRow {
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Timestamp>)]
            last_used_at: Option<chrono::NaiveDateTime>,
        }

        let row: LastUsedRow =
            diesel::sql_query("SELECT last_used_at FROM api_tokens WHERE id = $1")
                .bind::<diesel::sql_types::Uuid, _>(id)
                .get_result(&mut self.lock_connection)
                .expect("stored last_used_at");

        row.last_used_at
    }

    pub fn stored_created_at(&mut self, id: uuid::Uuid) -> chrono::NaiveDateTime {
        #[derive(diesel::QueryableByName)]
        struct CreatedAtRow {
            #[diesel(sql_type = diesel::sql_types::Timestamp)]
            created_at: chrono::NaiveDateTime,
        }

        let row: CreatedAtRow =
            diesel::sql_query("SELECT created_at FROM api_tokens WHERE id = $1")
                .bind::<diesel::sql_types::Uuid, _>(id)
                .get_result(&mut self.lock_connection)
                .expect("stored created_at");

        row.created_at
    }

    pub fn stored_expires_at(&mut self, id: uuid::Uuid) -> chrono::NaiveDateTime {
        #[derive(diesel::QueryableByName)]
        struct ExpiresAtRow {
            #[diesel(sql_type = diesel::sql_types::Timestamp)]
            expires_at: chrono::NaiveDateTime,
        }

        let row: ExpiresAtRow =
            diesel::sql_query("SELECT expires_at FROM api_tokens WHERE id = $1")
                .bind::<diesel::sql_types::Uuid, _>(id)
                .get_result(&mut self.lock_connection)
                .expect("stored expires_at");

        row.expires_at
    }

    /// Makes the `last_used_at` refresh for one token fail, so a test can
    /// prove the refresh is best-effort. Scoped to `id` so other tokens in
    /// the shared test database are untouched.
    pub fn block_last_used_update(&mut self, id: uuid::Uuid) {
        let trigger = format!("block_last_used_{}", id.as_simple());
        let function = format!("block_last_used_fn_{}", id.as_simple());

        diesel::sql_query(format!(
            "CREATE OR REPLACE FUNCTION {function}() RETURNS trigger AS $$ BEGIN RAISE EXCEPTION 'last_used_at blocked for test'; END; $$ LANGUAGE plpgsql"
        ))
        .execute(&mut self.lock_connection)
        .expect("create blocking function");

        diesel::sql_query(format!(
            "CREATE TRIGGER {trigger} BEFORE UPDATE ON api_tokens FOR EACH ROW WHEN (OLD.id = '{}') EXECUTE FUNCTION {function}()",
            id.as_simple()
        ))
        .execute(&mut self.lock_connection)
        .expect("create blocking trigger");
    }

    pub fn unblock_last_used_update(&mut self, id: uuid::Uuid) {
        let trigger = format!("block_last_used_{}", id.as_simple());
        let function = format!("block_last_used_fn_{}", id.as_simple());

        let _ = diesel::sql_query(format!("DROP TRIGGER IF EXISTS {trigger} ON api_tokens"))
            .execute(&mut self.lock_connection);
        let _ = diesel::sql_query(format!("DROP FUNCTION IF EXISTS {function}()"))
            .execute(&mut self.lock_connection);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let connection = &mut self.lock_connection;

        if !self.created_resume_ids.is_empty() {
            use domain::schema::resumes::dsl as resumes_dsl;

            // A variant references its base, so variants must be deleted first
            // or the base delete is rejected by the foreign key.
            let variant_ids: Vec<uuid::Uuid> = resumes_dsl::resumes
                .filter(resumes_dsl::id.eq_any(&self.created_resume_ids))
                .filter(resumes_dsl::base_resume_id.is_not_null())
                .select(resumes_dsl::id)
                .load(connection)
                .unwrap_or_default();

            let base_ids: Vec<uuid::Uuid> = self
                .created_resume_ids
                .iter()
                .copied()
                .filter(|id| !variant_ids.contains(id))
                .collect();

            for resume_id in variant_ids.iter().chain(base_ids.iter()) {
                match diesel::delete(resumes_dsl::resumes.find(*resume_id)).execute(connection) {
                    Ok(_) => println!("✓ Deleted resume ID {}", resume_id),
                    Err(e) => eprintln!("✗ Failed to delete resume ID {}: {}", resume_id, e),
                }
            }
        }

        for session_id in &self.created_session_ids {
            let Ok(session_uuid) = session_id.parse::<uuid::Uuid>() else {
                continue;
            };
            let _ = diesel::sql_query("DELETE FROM sessions WHERE id = $1")
                .bind::<diesel::sql_types::Uuid, _>(session_uuid)
                .execute(connection);
        }

        if !self.created_user_ids.is_empty() {
            use domain::schema::users::dsl as users_dsl;

            for user_id in &self.created_user_ids {
                let _ = diesel::delete(users_dsl::users.find(user_id)).execute(connection);
            }
        }

        diesel::sql_query(format!("SELECT pg_advisory_unlock({})", self.lock_key))
            .execute(&mut self.lock_connection)
            .expect("release advisory lock");
    }
}
