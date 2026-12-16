use rocket::http::{ContentType, Header, Status};
use serde_json::Value;

mod support;

fn dispatch_json(request: rocket::local::blocking::LocalRequest<'_>) -> (Status, Value) {
    let response = request.dispatch();
    let status = response.status();
    let body = response.into_string().unwrap_or_default();
    let json = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, json)
}

fn mint_with(
    client: &rocket::local::blocking::Client,
    auth: Header<'static>,
    payload: Value,
) -> (Status, Value) {
    let request = client
        .post("/api/auth/tokens")
        .header(auth)
        .header(ContentType::JSON)
        .body(payload.to_string());
    dispatch_json(request)
}

mod rest_contract {
    use super::*;
    use chrono::NaiveDateTime;

    fn parse_timestamp(value: &Value) -> NaiveDateTime {
        let raw = value.as_str().expect("timestamp string");
        NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f").expect("naive timestamp")
    }

    #[test]
    fn mint_returns_plaintext_once_and_metadata() {
        let mut fixture = support::Fixture::new(9_231_001);
        let owner = support::register_and_login(fixture.client(), "token.mint");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (status, json) = mint_with(
            fixture.client(),
            support::auth_header(&owner.token),
            serde_json::json!({ "label": "JobPilot agent" }),
        );

        assert_eq!(status, Status::Created, "mint should answer 201");

        let token = json["body"]["token"].as_str().expect("plaintext token");
        assert!(
            token.parse::<uuid::Uuid>().is_ok(),
            "plaintext token must be a UUID"
        );
        assert!(
            json["body"]["id"]
                .as_str()
                .is_some_and(|id| id.parse::<uuid::Uuid>().is_ok()),
            "token id must be a UUID"
        );
        assert_eq!(json["body"]["label"].as_str(), Some("JobPilot agent"));

        let created_at = parse_timestamp(&json["body"]["created_at"]);
        let expires_at = parse_timestamp(&json["body"]["expires_at"]);
        assert_eq!(
            (expires_at - created_at).num_days(),
            365,
            "expiry is exactly 365 days after creation"
        );

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (status, list) = dispatch_json(request);
        assert_eq!(status, Status::Ok);

        let items = list["body"].as_array().expect("token list");
        assert_eq!(items.len(), 1);
        assert!(
            items[0].get("token").is_none(),
            "list must never carry the plaintext"
        );
    }

    #[test]
    fn list_returns_metadata_only_newest_first() {
        let mut fixture = support::Fixture::new(9_231_002);
        let owner = support::register_and_login(fixture.client(), "token.list");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (first_id, _) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("first"),
        );
        let (second_id, _) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("second"),
        );

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (status, list) = dispatch_json(request);
        assert_eq!(status, Status::Ok);

        let items = list["body"].as_array().expect("token list");
        assert_eq!(items.len(), 2, "both tokens are listed");
        assert_eq!(
            items[0]["id"].as_str(),
            Some(second_id.to_string().as_str()),
            "newest token first"
        );
        assert_eq!(items[1]["id"].as_str(), Some(first_id.to_string().as_str()));

        for item in items {
            for field in [
                "id",
                "label",
                "created_at",
                "expires_at",
                "last_used_at",
                "revoked_at",
            ] {
                assert!(
                    item.get(field).is_some(),
                    "summary must carry the `{field}` field"
                );
            }
            assert!(item.get("token").is_none(), "no plaintext in summaries");
            assert!(item.get("token_hash").is_none(), "no digest in summaries");
        }

        let revoke = fixture
            .client()
            .delete(format!("/api/auth/tokens/{first_id}"))
            .header(support::auth_header(&owner.token))
            .dispatch();
        assert_eq!(revoke.status(), Status::NoContent);

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (_, list) = dispatch_json(request);
        let items = list["body"].as_array().expect("token list");
        assert_eq!(items.len(), 2, "revoked tokens stay listed");
        let revoked = items
            .iter()
            .find(|item| item["id"].as_str() == Some(first_id.to_string().as_str()))
            .expect("revoked token row");
        assert!(
            revoked["revoked_at"].as_str().is_some(),
            "revoked row carries revoked_at"
        );
    }

    #[test]
    fn revoke_is_idempotent_and_owner_scoped() {
        let mut fixture = support::Fixture::new(9_231_003);
        let owner = support::register_and_login(fixture.client(), "token.revoke.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());
        let other = support::register_and_login(fixture.client(), "token.revoke.other");
        fixture.track_user_id(other.user_id);
        fixture.track_session_id(other.token.clone());

        let (token_id, _) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("revocable"),
        );

        let first = fixture
            .client()
            .delete(format!("/api/auth/tokens/{token_id}"))
            .header(support::auth_header(&owner.token))
            .dispatch();
        assert_eq!(first.status(), Status::NoContent);

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (_, list) = dispatch_json(request);
        let revoked_at_before = list["body"][0]["revoked_at"]
            .as_str()
            .expect("revoked_at after first revoke")
            .to_string();

        let second = fixture
            .client()
            .delete(format!("/api/auth/tokens/{token_id}"))
            .header(support::auth_header(&owner.token))
            .dispatch();
        assert_eq!(
            second.status(),
            Status::NoContent,
            "repeat revoke is a no-op"
        );

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (_, list) = dispatch_json(request);
        assert_eq!(
            list["body"][0]["revoked_at"].as_str(),
            Some(revoked_at_before.as_str()),
            "repeat revoke must not rewrite revoked_at"
        );

        let unknown = fixture
            .client()
            .delete(format!("/api/auth/tokens/{}", uuid::Uuid::now_v7()))
            .header(support::auth_header(&owner.token))
            .dispatch();
        assert_eq!(unknown.status(), Status::NotFound, "unknown id is 404");

        let foreign = fixture
            .client()
            .delete(format!("/api/auth/tokens/{token_id}"))
            .header(support::auth_header(&other.token))
            .dispatch();
        assert_eq!(
            foreign.status(),
            Status::NotFound,
            "another owner's token id is indistinguishable from an unknown one"
        );

        let malformed = fixture
            .client()
            .delete("/api/auth/tokens/not-a-uuid")
            .header(support::auth_header(&owner.token))
            .dispatch();
        assert_eq!(malformed.status(), Status::UnprocessableEntity);
        let body = malformed.into_string().expect("malformed body");
        let json: Value = serde_json::from_str(&body).expect("envelope json");
        assert!(
            json["body"].is_string(),
            "malformed path params answer with the string envelope"
        );
    }

    #[test]
    fn label_validation_and_unknown_body_key() {
        let mut fixture = support::Fixture::new(9_231_004);
        let owner = support::register_and_login(fixture.client(), "token.label");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (status, json) = mint_with(
            fixture.client(),
            support::auth_header(&owner.token),
            serde_json::json!({ "label": "   " }),
        );
        assert_eq!(status, Status::Created);
        assert!(
            json["body"]["label"].is_null(),
            "blank label normalizes to null"
        );

        let (status, _) = mint_with(
            fixture.client(),
            support::auth_header(&owner.token),
            serde_json::json!({ "label": "x".repeat(257) }),
        );
        assert_eq!(status, Status::BadRequest, "over-long label is a 400");

        let (status, _) = mint_with(
            fixture.client(),
            support::auth_header(&owner.token),
            serde_json::json!({ "label": "x", "expires_at": "2030-01-01T00:00:00" }),
        );
        assert_eq!(
            status,
            Status::UnprocessableEntity,
            "a client-supplied expiry must be rejected, never ignored"
        );

        let (status, json) = mint_with(
            fixture.client(),
            support::auth_header(&owner.token),
            serde_json::json!({}),
        );
        assert_eq!(status, Status::Created, "empty body mints without a label");
        assert!(json["body"]["label"].is_null());
    }

    #[test]
    fn token_routes_accept_token_credentials() {
        let mut fixture = support::Fixture::new(9_231_005);
        let owner = support::register_and_login(fixture.client(), "token.authority");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (_, first_token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("first"),
        );

        let (status, json) = mint_with(
            fixture.client(),
            support::auth_header(&first_token),
            serde_json::json!({ "label": "sibling" }),
        );
        assert_eq!(status, Status::Created, "a token may mint a sibling token");

        let sibling_id = support::resume_uuid(&json["body"]["id"]);

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&first_token));
        let (status, list) = dispatch_json(request);
        assert_eq!(status, Status::Ok);
        assert_eq!(list["body"].as_array().expect("list").len(), 2);

        let revoke = fixture
            .client()
            .delete(format!("/api/auth/tokens/{sibling_id}"))
            .header(support::auth_header(&first_token))
            .dispatch();
        assert_eq!(revoke.status(), Status::NoContent);
    }

    #[test]
    fn unauthenticated_requests_are_401() {
        let mut fixture = support::Fixture::new(9_231_006);
        let owner = support::register_and_login(fixture.client(), "token.anon");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let mint = fixture
            .client()
            .post("/api/auth/tokens")
            .header(ContentType::JSON)
            .body(serde_json::json!({}).to_string())
            .dispatch();
        assert_eq!(mint.status(), Status::Unauthorized);

        let list = fixture.client().get("/api/auth/tokens").dispatch();
        assert_eq!(list.status(), Status::Unauthorized);

        let revoke = fixture
            .client()
            .delete(format!("/api/auth/tokens/{}", uuid::Uuid::now_v7()))
            .dispatch();
        assert_eq!(revoke.status(), Status::Unauthorized);
    }
}

fn create_resume(
    client: &rocket::local::blocking::Client,
    auth: Header<'static>,
    visibility: &str,
    email_prefix: &str,
) -> uuid::Uuid {
    let payload = serde_json::json!({
        "name": "Token Resume",
        "profile_image_url": null,
        "location": "Somewhere",
        "email": support::unique_email(email_prefix),
        "github_url": null,
        "mobile_number": null,
        "visibility": visibility
    });

    let response = client
        .post("/api/new_resume")
        .header(auth)
        .header(ContentType::JSON)
        .body(payload.to_string())
        .dispatch();

    assert_eq!(response.status(), Status::Created, "resume create");

    let body = response.into_string().expect("create body");
    let json: Value = serde_json::from_str(&body).expect("valid json");
    support::resume_uuid(&json["body"]["id"])
}

/// A live `/api/ws` connection driven from the test thread.
struct WsConn {
    _runtime: rocket::tokio::runtime::Runtime,
    shutdown: rocket::Shutdown,
    commands: rocket::tokio::sync::mpsc::UnboundedSender<String>,
    frames: std::sync::mpsc::Receiver<String>,
}

impl WsConn {
    fn open(hub: api::realtime::Hub, port: u16) -> Self {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let (frame_tx, frame_rx) = std::sync::mpsc::channel::<String>();
        let (command_tx, mut command_rx) = rocket::tokio::sync::mpsc::unbounded_channel::<String>();
        let runtime = rocket::tokio::runtime::Runtime::new().expect("tokio runtime");

        let shutdown = runtime.block_on(async move {
            let rocket =
                api::build_rocket_with_hub(hub, shared::node_config::NodeConfig { port: 53421 })
                    .configure(
                        rocket::Config::figment()
                            .merge(("address", "127.0.0.1"))
                            .merge(("port", port)),
                    );

            let ignited = rocket.ignite().await.expect("ignite rocket");
            let shutdown = ignited.shutdown();
            rocket::tokio::spawn(async move {
                let _ = ignited.launch().await;
            });

            rocket::tokio::time::sleep(std::time::Duration::from_millis(150)).await;

            let ws_url = format!("ws://127.0.0.1:{}/api/ws", port);
            let (socket, _) = tokio_tungstenite::connect_async(&ws_url)
                .await
                .expect("connect websocket");
            let (mut sink, mut stream) = socket.split();

            rocket::tokio::spawn(async move {
                while let Some(text) = command_rx.recv().await {
                    if sink.send(Message::Text(text.into())).await.is_err() {
                        return;
                    }
                }
            });

            rocket::tokio::spawn(async move {
                while let Some(Ok(message)) = stream.next().await {
                    if let Message::Text(text) = message
                        && frame_tx.send(text.to_string()).is_err()
                    {
                        return;
                    }
                }
            });

            shutdown
        });

        WsConn {
            _runtime: runtime,
            shutdown,
            commands: command_tx,
            frames: frame_rx,
        }
    }

    fn send(&self, message: Value) {
        self.commands
            .send(message.to_string())
            .expect("send websocket message");
    }

    fn next_frame(&self) -> Value {
        let raw = self
            .frames
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("expected a websocket frame");
        serde_json::from_str(&raw).expect("valid frame json")
    }

    /// Waits for a frame with a short timeout so a caller can retry the
    /// publishing mutation while the subscription is still being registered.
    fn try_frame(&self, within: std::time::Duration) -> Option<Value> {
        let raw = self.frames.recv_timeout(within).ok()?;
        serde_json::from_str(&raw).ok()
    }
}

impl Drop for WsConn {
    fn drop(&mut self) {
        self.shutdown.clone().notify();
    }
}

mod resolution {
    use super::*;

    fn me_status(client: &rocket::local::blocking::Client, header: Header<'static>) -> Status {
        client
            .get("/api/auth/me")
            .header(header)
            .dispatch()
            .status()
    }

    #[test]
    fn minted_token_authenticates_strict_and_optional_routes() {
        let mut fixture = support::Fixture::new(9_231_010);
        let owner = support::register_and_login(fixture.client(), "token.auth");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let private_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.auth.private",
        );
        fixture.track_resume_id(private_id);
        let public_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "public",
            "token.auth.public",
        );
        fixture.track_resume_id(public_id);

        let (_, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("agent"),
        );

        assert_eq!(
            me_status(fixture.client(), support::auth_header(&token)),
            Status::Ok,
            "a minted token authenticates the strict probe route"
        );

        let private_read = fixture
            .client()
            .get(format!("/api/resume/{private_id}"))
            .header(support::auth_header(&token))
            .dispatch();
        assert_eq!(
            private_read.status(),
            Status::Ok,
            "owner token reads private"
        );

        let public_read = fixture
            .client()
            .get(format!("/api/resume/{public_id}"))
            .header(support::auth_header(&token))
            .dispatch();
        assert_eq!(public_read.status(), Status::Ok);
    }

    #[test]
    fn garbage_uuid_bearer_is_401_on_strict_and_anonymous_on_optional() {
        let mut fixture = support::Fixture::new(9_231_011);
        let owner = support::register_and_login(fixture.client(), "token.garbage");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let private_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.garbage.private",
        );
        fixture.track_resume_id(private_id);
        let public_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "public",
            "token.garbage.public",
        );
        fixture.track_resume_id(public_id);

        let garbage = uuid::Uuid::now_v7();
        let header = support::auth_header(&garbage.to_string());

        assert_eq!(
            me_status(fixture.client(), header.clone()),
            Status::Unauthorized,
            "an unknown bearer stays strict-401"
        );

        let private_read = fixture
            .client()
            .get(format!("/api/resume/{private_id}"))
            .header(header.clone())
            .dispatch();
        assert_eq!(
            private_read.status(),
            Status::NotFound,
            "an unknown bearer degrades to anonymous on read routes"
        );

        let public_read = fixture
            .client()
            .get(format!("/api/resume/{public_id}"))
            .header(header)
            .dispatch();
        assert_eq!(public_read.status(), Status::Ok);
    }

    #[test]
    fn non_owner_token_reads_a_private_resume_as_anonymous() {
        let mut fixture = support::Fixture::new(9_231_017);
        let owner = support::register_and_login(fixture.client(), "token.foreign.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());
        let other = support::register_and_login(fixture.client(), "token.foreign.other");
        fixture.track_user_id(other.user_id);
        fixture.track_session_id(other.token.clone());

        let private_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.foreign.private",
        );
        fixture.track_resume_id(private_id);
        let public_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "public",
            "token.foreign.public",
        );
        fixture.track_resume_id(public_id);

        let (_, other_token) = support::mint_token(
            fixture.client(),
            support::auth_header(&other.token),
            Some("foreign"),
        );

        let private_status = fixture
            .client()
            .get(format!("/api/resume/{private_id}"))
            .header(support::auth_header(&other_token))
            .dispatch()
            .status();
        assert_eq!(
            private_status,
            Status::NotFound,
            "another user's valid token reads a private resume as an anonymous caller"
        );

        let public_status = fixture
            .client()
            .get(format!("/api/resume/{public_id}"))
            .header(support::auth_header(&other_token))
            .dispatch()
            .status();
        assert_eq!(
            public_status,
            Status::Ok,
            "the same token still widens a public read"
        );
    }

    #[test]
    fn revoked_and_expired_tokens_behave_like_unknown() {
        let mut fixture = support::Fixture::new(9_231_012);
        let owner = support::register_and_login(fixture.client(), "token.dead");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let private_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.dead.private",
        );
        fixture.track_resume_id(private_id);
        let public_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "public",
            "token.dead.public",
        );
        fixture.track_resume_id(public_id);

        let (revoked_id, revoked_token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("revoked"),
        );
        let revoke_status = fixture
            .client()
            .delete(format!("/api/auth/tokens/{revoked_id}"))
            .header(support::auth_header(&owner.token))
            .dispatch()
            .status();
        assert_eq!(revoke_status, Status::NoContent);

        assert_eq!(
            me_status(fixture.client(), support::auth_header(&revoked_token)),
            Status::Unauthorized
        );
        let revoked_read_status = fixture
            .client()
            .get(format!("/api/resume/{private_id}"))
            .header(support::auth_header(&revoked_token))
            .dispatch()
            .status();
        assert_eq!(revoked_read_status, Status::NotFound);

        let (expired_id, expired_token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("expired"),
        );
        fixture.expire_api_token(expired_id);

        assert_eq!(
            me_status(fixture.client(), support::auth_header(&expired_token)),
            Status::Unauthorized
        );
        let expired_read = fixture
            .client()
            .get(format!("/api/resume/{private_id}"))
            .header(support::auth_header(&expired_token))
            .dispatch();
        assert_eq!(expired_read.status(), Status::NotFound);
        let expired_public = fixture
            .client()
            .get(format!("/api/resume/{public_id}"))
            .header(support::auth_header(&expired_token))
            .dispatch();
        assert_eq!(
            expired_public.status(),
            Status::Ok,
            "an expired token reads public rows as an anonymous caller"
        );
    }

    #[test]
    fn lowercase_bearer_prefix_authenticates() {
        let mut fixture = support::Fixture::new(9_231_013);
        let owner = support::register_and_login(fixture.client(), "token.lower");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (_, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("lower"),
        );

        let header = Header::new("Authorization", format!("bearer {token}"));
        assert_eq!(me_status(fixture.client(), header), Status::Ok);
    }

    #[test]
    fn ws_subscription_survives_token_revocation() {
        let mut fixture = support::Fixture::new(9_231_014);
        let owner = support::register_and_login(fixture.client(), "token.ws.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let resume_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.ws.resume",
        );
        fixture.track_resume_id(resume_id);

        let (token_id, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("ws"),
        );

        let ws = WsConn::open(fixture.hub.clone(), 19_401);
        ws.send(serde_json::json!({
            "type": "subscribe",
            "resume_id": resume_id,
            "token": token
        }));

        let frame = publish_until_frame(&ws, &mut fixture, &owner.token, resume_id, "Updated once");
        assert_eq!(frame["type"], "resume.changed", "owner token subscribes");

        let revoke_status = fixture
            .client()
            .delete(format!("/api/auth/tokens/{token_id}"))
            .header(support::auth_header(&owner.token))
            .dispatch()
            .status();
        assert_eq!(revoke_status, Status::NoContent);

        let frame =
            publish_until_frame(&ws, &mut fixture, &owner.token, resume_id, "Updated twice");
        assert_eq!(
            frame["type"], "resume.changed",
            "a live subscription keeps delivering after its token is revoked"
        );
    }

    /// Publishes a change and returns the frame it produced. The subscribe
    /// message is processed asynchronously, so a single publish can land
    /// before the subscription exists; retrying keeps the test stable
    /// without weakening what it proves.
    fn publish_until_frame(
        ws: &WsConn,
        fixture: &mut support::Fixture,
        session: &str,
        resume_id: uuid::Uuid,
        location: &str,
    ) -> Value {
        for _ in 0..5 {
            let update = serde_json::json!({ "location": location });
            let status = fixture
                .client()
                .put(format!("/api/resume/{resume_id}"))
                .header(support::auth_header(session))
                .header(ContentType::JSON)
                .body(update.to_string())
                .dispatch()
                .status();
            assert_eq!(status, Status::Ok);

            if let Some(frame) = ws.try_frame(std::time::Duration::from_millis(700)) {
                return frame;
            }
        }

        panic!("expected a resume.changed frame");
    }

    #[test]
    fn non_owner_token_is_forbidden_on_private_ws() {
        let mut fixture = support::Fixture::new(9_231_015);
        let owner = support::register_and_login(fixture.client(), "token.ws.owner2");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());
        let other = support::register_and_login(fixture.client(), "token.ws.other");
        fixture.track_user_id(other.user_id);
        fixture.track_session_id(other.token.clone());

        let resume_id = create_resume(
            fixture.client(),
            support::auth_header(&owner.token),
            "private",
            "token.ws.private",
        );
        fixture.track_resume_id(resume_id);

        let (_, other_token) = support::mint_token(
            fixture.client(),
            support::auth_header(&other.token),
            Some("ws other"),
        );

        let ws = WsConn::open(fixture.hub.clone(), 19_402);
        ws.send(serde_json::json!({
            "type": "subscribe",
            "resume_id": resume_id,
            "token": other_token
        }));

        let frame = ws.next_frame();
        assert_eq!(frame["message"], "forbidden");
    }

    #[test]
    fn last_used_at_is_stamped_and_throttled() {
        let mut fixture = support::Fixture::new(9_231_016);
        let owner = support::register_and_login(fixture.client(), "token.used");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (token_id, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("used"),
        );
        let header = support::auth_header(&token);

        assert!(
            fixture.stored_last_used_at(token_id).is_none(),
            "a fresh token has never been used"
        );

        assert_eq!(me_status(fixture.client(), header.clone()), Status::Ok);
        let first_use = fixture
            .stored_last_used_at(token_id)
            .expect("first use stamps last_used_at");

        assert_eq!(me_status(fixture.client(), header.clone()), Status::Ok);
        assert_eq!(
            fixture.stored_last_used_at(token_id),
            Some(first_use),
            "an immediate second use must not rewrite last_used_at"
        );

        fixture.backdate_last_used(token_id);
        assert_eq!(me_status(fixture.client(), header.clone()), Status::Ok);
        let refreshed = fixture
            .stored_last_used_at(token_id)
            .expect("stale value is refreshed");
        assert!(
            refreshed > first_use,
            "a use after the hourly window refreshes last_used_at"
        );

        fixture.block_last_used_update(token_id);
        assert_eq!(
            me_status(fixture.client(), header),
            Status::Ok,
            "a failed last_used_at refresh must not fail the request"
        );
        fixture.unblock_last_used_update(token_id);
    }
}

mod logout {
    use super::*;

    fn logout_status(client: &rocket::local::blocking::Client, header: Header<'static>) -> Status {
        client
            .post("/api/auth/logout")
            .header(header)
            .dispatch()
            .status()
    }

    fn me_status(client: &rocket::local::blocking::Client, header: Header<'static>) -> Status {
        client
            .get("/api/auth/me")
            .header(header)
            .dispatch()
            .status()
    }

    #[test]
    fn logout_with_api_token_revokes_only_that_token() {
        let mut fixture = support::Fixture::new(9_231_020);
        let owner = support::register_and_login(fixture.client(), "token.logout.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (token_id, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("logout me"),
        );

        assert_eq!(
            logout_status(fixture.client(), support::auth_header(&token)),
            Status::Ok,
            "logout accepts a token credential"
        );

        assert_eq!(
            me_status(fixture.client(), support::auth_header(&token)),
            Status::Unauthorized,
            "the presented token is revoked"
        );
        assert_eq!(
            me_status(fixture.client(), support::auth_header(&owner.token)),
            Status::Ok,
            "the login session is untouched"
        );

        let request = fixture
            .client()
            .get("/api/auth/tokens")
            .header(support::auth_header(&owner.token));
        let (status, list) = dispatch_json(request);
        assert_eq!(status, Status::Ok);
        let revoked = list["body"]
            .as_array()
            .expect("token list")
            .iter()
            .find(|item| item["id"].as_str() == Some(token_id.to_string().as_str()))
            .expect("revoked token row");
        assert!(revoked["revoked_at"].as_str().is_some());
    }

    #[test]
    fn logout_with_session_leaves_tokens_working() {
        let mut fixture = support::Fixture::new(9_231_021);
        let owner = support::register_and_login(fixture.client(), "token.logout.session");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let (_, token) = support::mint_token(
            fixture.client(),
            support::auth_header(&owner.token),
            Some("survive logout"),
        );

        assert_eq!(
            logout_status(fixture.client(), support::auth_header(&owner.token)),
            Status::Ok
        );

        assert_eq!(
            me_status(fixture.client(), support::auth_header(&owner.token)),
            Status::Unauthorized,
            "the login session is dead"
        );
        assert_eq!(
            me_status(fixture.client(), support::auth_header(&token)),
            Status::Ok,
            "logging out must not kill automation tokens"
        );
    }
}

mod use_cases {
    use super::*;
    use application::auth::tokens;
    use application::error::ApplicationError;
    use domain::models::NewApiTokenRequest;

    fn request(label: Option<&str>) -> NewApiTokenRequest {
        NewApiTokenRequest {
            label: label.map(str::to_string),
        }
    }

    #[test]
    fn mint_use_case_sets_fixed_expiry_and_hashes_token() {
        let mut fixture = support::Fixture::new(9_231_030);
        let owner = support::register_and_login(fixture.client(), "token.usecase.mint");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let minted = tokens::mint(owner.user_id, request(Some("agent"))).expect("mint");

        assert!(
            minted.token.parse::<uuid::Uuid>().is_ok(),
            "plaintext is a UUID"
        );
        assert_eq!(minted.label.as_deref(), Some("agent"));

        let stored_hash = fixture.stored_token_hash(minted.id);
        assert_eq!(
            stored_hash.len(),
            64,
            "stored value is a sha-256 hex digest"
        );
        assert!(
            stored_hash
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "digest is lowercase hex"
        );
        assert_ne!(stored_hash, minted.token, "plaintext is never stored");

        let created_at = fixture.stored_created_at(minted.id);
        let expires_at = fixture.stored_expires_at(minted.id);
        assert_eq!(
            (expires_at - created_at).num_days(),
            365,
            "expiry is exactly one year after creation"
        );
    }

    #[test]
    fn list_use_case_orders_newest_first() {
        let mut fixture = support::Fixture::new(9_231_031);
        let owner = support::register_and_login(fixture.client(), "token.usecase.list");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let first = tokens::mint(owner.user_id, request(Some("first"))).expect("first mint");
        let second = tokens::mint(owner.user_id, request(Some("second"))).expect("second mint");

        let listed = tokens::list(owner.user_id).expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, second.id, "newest first");
        assert_eq!(listed[1].id, first.id);
    }

    #[test]
    fn revoke_use_case_is_owner_scoped_and_idempotent() {
        let mut fixture = support::Fixture::new(9_231_032);
        let owner = support::register_and_login(fixture.client(), "token.usecase.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());
        let other = support::register_and_login(fixture.client(), "token.usecase.other");
        fixture.track_user_id(other.user_id);
        fixture.track_session_id(other.token.clone());

        let minted = tokens::mint(owner.user_id, request(None)).expect("mint");

        tokens::revoke(owner.user_id, minted.id).expect("first revoke");
        tokens::revoke(owner.user_id, minted.id).expect("repeat revoke is a no-op");

        assert!(matches!(
            tokens::revoke(other.user_id, minted.id),
            Err(ApplicationError::NotFound(_))
        ));
        assert!(matches!(
            tokens::revoke(owner.user_id, uuid::Uuid::now_v7()),
            Err(ApplicationError::NotFound(_))
        ));
    }

    #[test]
    fn label_is_trimmed_and_capped() {
        let mut fixture = support::Fixture::new(9_231_033);
        let owner = support::register_and_login(fixture.client(), "token.usecase.label");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());

        let minted = tokens::mint(owner.user_id, request(Some("  padded  "))).expect("mint");
        assert_eq!(minted.label.as_deref(), Some("padded"), "label is trimmed");

        let blank = tokens::mint(owner.user_id, request(Some("   "))).expect("mint");
        assert!(blank.label.is_none(), "blank label normalizes to null");

        let long = "x".repeat(257);
        assert!(matches!(
            tokens::mint(owner.user_id, request(Some(&long))),
            Err(ApplicationError::BadRequest(_))
        ));
    }
}

mod cli_support {
    use super::*;
    use application::auth::tokens;
    use application::error::ApplicationError;
    use domain::models::NewApiTokenRequest;

    #[test]
    fn mint_for_email_unknown_email_is_not_found() {
        let _fixture = support::Fixture::new(9_231_040);

        let err = tokens::mint_for_email("nobody@example.com", None)
            .err()
            .expect("unknown email");
        assert!(
            matches!(err, ApplicationError::NotFound(_)),
            "an unknown email is a not-found, not an internal error"
        );
    }

    #[test]
    fn revoke_for_email_rejects_other_owner() {
        let mut fixture = support::Fixture::new(9_231_041);
        let owner = support::register_and_login(fixture.client(), "token.cli.owner");
        fixture.track_user_id(owner.user_id);
        fixture.track_session_id(owner.token.clone());
        let other = support::register_and_login(fixture.client(), "token.cli.other");
        fixture.track_user_id(other.user_id);
        fixture.track_session_id(other.token.clone());

        let minted = tokens::mint(owner.user_id, NewApiTokenRequest { label: None })
            .expect("mint for owner");

        assert!(matches!(
            tokens::revoke_for_email(&other.email, minted.id),
            Err(ApplicationError::NotFound(_))
        ));

        tokens::revoke_for_email(&owner.email, minted.id).expect("owner revokes own token");

        let listed = tokens::list_for_email(&owner.email).expect("list by email");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].revoked_at.is_some());
    }
}
