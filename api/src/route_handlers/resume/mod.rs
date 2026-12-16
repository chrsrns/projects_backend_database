use crate::error::ApiError;

pub type JsonResult<T> =
    Result<rocket::serde::json::Json<shared::response_models::Response<T>>, ApiError>;

pub type CustomJsonResult<T> = Result<
    rocket::response::status::Custom<
        rocket::serde::json::Json<shared::response_models::Response<T>>,
    >,
    ApiError,
>;

pub type NoContentResult = Result<rocket::response::status::NoContent, ApiError>;

pub type UnauthorizedJsonResult<T> = Result<
    rocket::serde::json::Json<shared::response_models::Response<T>>,
    rocket::response::status::Unauthorized<
        rocket::serde::json::Json<shared::response_models::Response<String>>,
    >,
>;

pub mod auth_handler;
pub mod education_handler;
pub mod frameworks_handler;
pub mod languages_handler;
pub mod markdown_handler;
pub mod pdf_handler;
pub mod portfolio_projects_handler;
pub mod resume_handler;
pub mod revision_handler;
pub mod skills_handler;
pub mod token_handler;
pub mod variant_handler;
pub mod work_experiences_handler;
