use std::io::Cursor;

use application::resume::pdf_export::export_resume_pdf;
use rocket::get;
use rocket::http::Status;
use rocket::request::Request;
use rocket::response::{Responder, Response as RocketResponse};
use shared::response_models::Response;
use uuid::Uuid;

use crate::auth::MaybeAuthSession;
use crate::error::ApiError;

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
        ("resume_id" = Uuid, Path, description = "Resume ID")
    ),
    responses(
        (status = 200, description = "PDF representation", body = inline(PdfBinary), content_type = "application/pdf"),
        (status = 404, description = "Not found", body = Response<String>, content_type = "application/json"),
        (status = 422, description = "Unprocessable entity", body = Response<String>, content_type = "application/json"),
        (status = 500, description = "Internal server error", body = Response<String>, content_type = "application/json"),
        (status = 503, description = "Service unavailable", body = Response<String>, content_type = "application/json"),
    )
)]
#[get("/resume/<resume_id>/export/pdf")]
pub async fn export_resume_pdf_handler(resume_id: Uuid, maybe_auth: MaybeAuthSession) -> PdfResult {
    let user_id = maybe_auth.0.map(|auth| auth.user_id);
    let export = export_resume_pdf(resume_id, user_id).await?;
    Ok(PdfResponse {
        bytes: export.bytes,
        filename: export.filename,
    })
}
