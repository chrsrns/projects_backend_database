use rocket::tokio::task;
use uuid::Uuid;

use crate::error::ApplicationError;
use crate::resume::pdf_document::{
    load_full_resume_for_pdf, resume_document_envelope_from_full_resume,
};
use crate::resume::pdf_rendering::{PdfPrintCaps, render_serialized_pdf};

pub struct PdfExport {
    pub bytes: Vec<u8>,
    pub filename: String,
}

/// Loads the accessible aggregate, releases its database connection before
/// queueing, and returns renderer-produced PDF bytes plus the deterministic
/// attachment filename.
pub async fn export_resume_pdf(
    resume_id: Uuid,
    user_id: Option<i32>,
    print_caps: PdfPrintCaps,
) -> Result<PdfExport, ApplicationError> {
    let (envelope, filename) = task::spawn_blocking(move || {
        let full = load_full_resume_for_pdf(resume_id, user_id)?;
        let filename = pdf_attachment_filename(&full.resume.name, resume_id);
        let envelope = resume_document_envelope_from_full_resume(full)?;
        Ok::<_, ApplicationError>((envelope, filename))
    })
    .await
    .map_err(|_| ApplicationError::Internal("PDF document loader failed".to_string()))??;

    let input_json = serde_json::to_vec(&envelope)
        .map_err(|err| ApplicationError::Internal(format!("PDF document encode failed: {err}")))?;
    let bytes = render_serialized_pdf(input_json, print_caps).await?;
    Ok(PdfExport { bytes, filename })
}

/// Implements the deterministic ASCII-kebab filename rule. Non-ASCII bytes
/// are dropped rather than converted into separators.
pub fn pdf_attachment_filename(name: &str, resume_id: Uuid) -> String {
    let mut stem = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            stem.push(ch.to_ascii_lowercase());
        } else if (ch.is_ascii_whitespace() || ch == '-' || ch == '_')
            && !stem.is_empty()
            && !stem.ends_with('-')
        {
            stem.push('-');
        }
    }
    while stem.ends_with('-') {
        stem.pop();
    }

    if stem.is_empty() {
        format!("resume-{resume_id}.pdf")
    } else {
        format!("{stem}.pdf")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_export_filename_lowercases_and_keeps_ascii_alphanumerics() {
        let id = Uuid::new_v4();
        assert_eq!(
            pdf_attachment_filename("Senior Backend Resume", id),
            "senior-backend-resume.pdf"
        );
    }

    #[test]
    fn pdf_export_filename_collapses_ascii_separators() {
        let id = Uuid::new_v4();
        assert_eq!(pdf_attachment_filename("A__B -- C", id), "a-b-c.pdf");
    }

    #[test]
    fn pdf_export_filename_drops_non_ascii_without_separator() {
        let id = Uuid::new_v4();
        assert_eq!(
            pdf_attachment_filename("  My Résumé—Dev  ", id),
            "my-rsumdev.pdf"
        );
    }

    #[test]
    fn pdf_export_filename_uses_uuid_fallback_when_stem_empty() {
        let id = Uuid::new_v4();
        assert_eq!(
            pdf_attachment_filename("!!!", id),
            format!("resume-{id}.pdf")
        );
    }
}
