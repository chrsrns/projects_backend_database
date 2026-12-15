use super::{CustomJsonResult, JsonResult, NoContentResult};
use crate::auth::AuthSession;
use application::auth::tokens;
use domain::models::{ApiTokenMinted, ApiTokenSummary, NewApiTokenRequest};
use rocket::http::Status;
use rocket::response::status::{Custom, NoContent};
use rocket::serde::json::Json;
use rocket::{delete, get, post};
use shared::response_models::Response;
use uuid::Uuid;

#[utoipa::path(
    post,
    path = "/auth/tokens",
    tag = "Auth",
    security(("bearerAuth" = [])),
    request_body(content = NewApiTokenRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Created", body = Response<ApiTokenMinted>, content_type = "application/json"),
        (status = 400, description = "Bad Request", body = Response<String>, content_type = "application/json"),
        (status = 401, description = "Unauthorized", body = Response<String>, content_type = "application/json"),
        (status = 422, description = "Unprocessable Entity", body = Response<String>, content_type = "application/json")
    )
)]
#[post("/auth/tokens", format = "application/json", data = "<payload>")]
pub fn mint_token_handler(
    auth: AuthSession,
    payload: Json<NewApiTokenRequest>,
) -> CustomJsonResult<ApiTokenMinted> {
    let minted = tokens::mint(auth.user_id, payload.into_inner())?;

    Ok(Custom(
        Status::Created,
        Json(Response { body: minted }),
    ))
}

#[utoipa::path(
    get,
    path = "/auth/tokens",
    tag = "Auth",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "OK", body = Response<Vec<ApiTokenSummary>>, content_type = "application/json"),
        (status = 401, description = "Unauthorized", body = Response<String>, content_type = "application/json")
    )
)]
#[get("/auth/tokens")]
pub fn list_tokens_handler(auth: AuthSession) -> JsonResult<Vec<ApiTokenSummary>> {
    let listed = tokens::list(auth.user_id)?;

    Ok(Json(Response { body: listed }))
}

#[utoipa::path(
    delete,
    path = "/auth/tokens/{id}",
    tag = "Auth",
    security(("bearerAuth" = [])),
    params(("id" = Uuid, Path, description = "API token id")),
    responses(
        (status = 204, description = "No Content"),
        (status = 401, description = "Unauthorized", body = Response<String>, content_type = "application/json"),
        (status = 404, description = "Not Found", body = Response<String>, content_type = "application/json"),
        (status = 422, description = "Unprocessable Entity", body = Response<String>, content_type = "application/json")
    )
)]
#[delete("/auth/tokens/<id>")]
pub fn revoke_token_handler(auth: AuthSession, id: Uuid) -> NoContentResult {
    tokens::revoke(auth.user_id, id)?;

    Ok(NoContent)
}
