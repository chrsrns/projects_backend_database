use rocket::http::{ContentType, Header, Status};
use serde_json::Value;

mod support;

fn dispatch_json(
    request: rocket::local::blocking::LocalRequest<'_>,
) -> (Status, Value) {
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
    use chrono::{DateTime, NaiveDateTime};

    fn parse_timestamp(value: &Value) -> NaiveDateTime {
        let raw = value.as_str().expect("timestamp string");
        DateTime::parse_from_rfc3339(raw)
            .expect("rfc3339 timestamp")
            .naive_utc()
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
            json["body"]["id"].as_str().is_some_and(|id| id.parse::<uuid::Uuid>().is_ok()),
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

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&owner.token),
        );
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

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&owner.token),
        );
        let (status, list) = dispatch_json(request);
        assert_eq!(status, Status::Ok);

        let items = list["body"].as_array().expect("token list");
        assert_eq!(items.len(), 2, "both tokens are listed");
        assert_eq!(
            items[0]["id"].as_str(),
            Some(second_id.to_string().as_str()),
            "newest token first"
        );
        assert_eq!(
            items[1]["id"].as_str(),
            Some(first_id.to_string().as_str())
        );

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

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&owner.token),
        );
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

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&owner.token),
        );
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
        assert_eq!(second.status(), Status::NoContent, "repeat revoke is a no-op");

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&owner.token),
        );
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

        let request = fixture.client().get("/api/auth/tokens").header(
            support::auth_header(&first_token),
        );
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
