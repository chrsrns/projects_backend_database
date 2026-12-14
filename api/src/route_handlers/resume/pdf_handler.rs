use std::io::Cursor;

use application::resume::pdf_export::export_resume_pdf;
use application::resume::pdf_rendering::PdfPrintCaps;
use rocket::form::FromForm;
use rocket::http::Status;
use rocket::request::{FromRequest, Outcome, Request};
use rocket::response::{Responder, Response as RocketResponse};
use rocket::{get, response::status::Custom, serde::json::Json};
use shared::response_models::Response;
use uuid::Uuid;

use crate::auth::MaybeAuthSession;
use crate::error::ApiError;

#[derive(FromForm)]
pub struct PrintCapParams<'f> {
    print_projects: Option<&'f str>,
    print_experiences: Option<&'f str>,
}

fn invalid_caps_error() -> ApiError {
    ApiError(Custom(
        Status::BadRequest,
        Json(Response {
            body: "invalid print cap parameters".to_string(),
        }),
    ))
}

/// Raw-query duplicate scan for print-cap keys. Rocket leniently ignores
/// duplicate singular form fields, so duplicates are detected here and the
/// handler answers 400.
pub struct PrintCapDuplicateScan {
    pub has_duplicates: bool,
}

#[rocket::async_trait]
impl<'r> FromRequest<'r> for PrintCapDuplicateScan {
    type Error = std::convert::Infallible;

    async fn from_request(request: &'r Request<'_>) -> Outcome<Self, Self::Error> {
        let mut projects = 0usize;
        let mut experiences = 0usize;
        if let Some(query) = request.uri().query() {
            for (name, _) in query.segments() {
                match name {
                    "print_projects" => projects += 1,
                    "print_experiences" => experiences += 1,
                    _ => {}
                }
            }
        }
        Outcome::Success(PrintCapDuplicateScan {
            has_duplicates: projects > 1 || experiences > 1,
        })
    }
}

fn parse_print_cap(raw: Option<&str>) -> Result<Option<u32>, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) => match value.parse::<u32>() {
            Ok(cap) if cap > 0 && value.chars().all(|ch| ch.is_ascii_digit()) => Ok(Some(cap)),
            _ => Err(invalid_caps_error()),
        },
    }
}

#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
#[allow(dead_code)]
struct PdfBinary(Vec<u8>);

pub struct PdfResponse {
    bytes: Vec<u8>,
    filename: String,
}

type PdfResult = Result<PdfResponse, ApiError>;

impl<'r> Responder<'r, 'static> for PdfResponse {
    fn respond_to(self, _req: &'r Request<'_>) -> rocket::response::Result<'static> {
        let mut builder = RocketResponse::build();
        builder.status(Status::Ok);
        builder.raw_header("Content-Type", "application/pdf");
        builder.raw_header(
            "Content-Disposition",
            format!("attachment; filename=\"{}\"", self.filename),
        );
        builder
            .sized_body(self.bytes.len(), Cursor::new(self.bytes))
            .ok()
    }
}

#[utoipa::path(
    get,
    path = "/resume/{resume_id}/export/pdf",
    tag = "Resumes",
    params(
        ("resume_id" = Uuid, Path, description = "Resume ID"),
        ("print_projects" = Option<u32>, Query, description = "Cap portfolio projects in print output"),
        ("print_experiences" = Option<u32>, Query, description = "Cap work experiences in print output")
    ),
    responses(
        (status = 200, description = "PDF representation", body = inline(PdfBinary), content_type = "application/pdf"),
        (status = 400, description = "Bad request", body = Response<String>, content_type = "application/json"),
        (status = 404, description = "Not found", body = Response<String>, content_type = "application/json"),
        (status = 422, description = "Unprocessable entity", body = Response<String>, content_type = "application/json"),
        (status = 500, description = "Internal server error", body = Response<String>, content_type = "application/json"),
        (status = 503, description = "Service unavailable", body = Response<String>, content_type = "application/json"),
    )
)]
#[get("/resume/<resume_id>/export/pdf?<caps..>")]
pub async fn export_resume_pdf_handler(
    resume_id: Uuid,
    maybe_auth: MaybeAuthSession,
    caps: Result<PrintCapParams<'_>, rocket::form::Errors<'_>>,
    duplicate_scan: PrintCapDuplicateScan,
) -> PdfResult {
    if duplicate_scan.has_duplicates {
        return Err(invalid_caps_error());
    }
    let caps = caps.map_err(|_| invalid_caps_error())?;
    let print_caps = PdfPrintCaps {
        projects: parse_print_cap(caps.print_projects)?,
        experiences: parse_print_cap(caps.print_experiences)?,
    };
    let user_id = maybe_auth.0.map(|auth| auth.user_id);
    let export = export_resume_pdf(resume_id, user_id, print_caps).await?;
    Ok(PdfResponse {
        bytes: export.bytes,
        filename: export.filename,
    })
}
