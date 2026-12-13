use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use infrastructure::image_fetch::{ImageFetcher, classify_profile_image_url, encode_data_url};
use infrastructure::pdf_renderer::{PdfRendererError, render_pdf, validate_renderer_config};

pub use infrastructure::pdf_renderer::PdfPrintCaps;
use rocket::tokio::sync::{OwnedSemaphorePermit, Semaphore};
use rocket::tokio::task;

use crate::error::ApplicationError;
use shared::resume_document::ResumeDocumentEnvelope;

const RENDERER_PATH_ENV: &str = "CSS_RESUME_RENDERER_PATH";
const WAITING_RENDER_SLOTS: usize = 4;
const INFLIGHT_RENDER_SLOTS: usize = 1;

/// Renders a schema-v2 envelope, embedding the profile image between
/// inflight-permit acquisition and input serialization (V285/V289): the
/// outbound fetch is serialized behind the same permit that bounds renderer
/// concurrency, so outbound image-fetch concurrency stays 1.
pub async fn render_document_pdf(
    envelope: ResumeDocumentEnvelope,
    print_caps: PdfPrintCaps,
) -> Result<Vec<u8>, ApplicationError> {
    let renderer_path = validated_renderer_path().await?;
    render_document_prevalidated(renderer_path, envelope, print_caps, process_limiter()).await
}

async fn render_document_prevalidated(
    renderer_path: PathBuf,
    mut envelope: ResumeDocumentEnvelope,
    print_caps: PdfPrintCaps,
    limiter: &RenderLimiter,
) -> Result<Vec<u8>, ApplicationError> {
    let _permit = limiter.acquire().await?;
    embed_profile_image(&mut envelope).await;
    let input_json = serde_json::to_vec(&envelope)
        .map_err(|err| ApplicationError::Internal(format!("PDF document encode failed: {err}")))?;
    task::spawn_blocking(move || render_pdf(&renderer_path, &input_json, &print_caps))
        .await
        .map_err(|_| ApplicationError::Internal("PDF renderer worker failed".to_string()))?
        .map_err(map_renderer_error)
}

/// Applies the disposition matrix (V287): pass-through values reach the
/// renderer verbatim, fetchable https URLs are fetched and embedded as data
/// URLs, and anything else — or any fetch failure — is nulled silently.
async fn embed_profile_image(envelope: &mut ResumeDocumentEnvelope) {
    let Some(stored) = envelope.document.resume.profile_image_url.clone() else {
        return;
    };
    match classify_profile_image_url(&stored) {
        infrastructure::image_fetch::ImageDisposition::PassThrough => {}
        infrastructure::image_fetch::ImageDisposition::Null => {
            envelope.document.resume.profile_image_url = None;
        }
        infrastructure::image_fetch::ImageDisposition::Fetch(url) => {
            let fetcher = ImageFetcher::production();
            envelope.document.resume.profile_image_url = match fetcher.fetch(&url).await {
                Some((mime, bytes)) => Some(encode_data_url(&mime, &bytes)),
                None => None,
            };
        }
    }
}

async fn validated_renderer_path() -> Result<PathBuf, ApplicationError> {
    task::spawn_blocking(|| {
        let Some(value) = std::env::var_os(RENDERER_PATH_ENV) else {
            return Err(PdfRendererError::RendererConfigUnavailable);
        };
        if value.is_empty() {
            return Err(PdfRendererError::RendererConfigUnavailable);
        }
        let path = PathBuf::from(value);
        validate_renderer_config(&path)?;
        Ok(path)
    })
    .await
    .map_err(|_| {
        ApplicationError::Internal("PDF renderer configuration worker failed".to_string())
    })?
    .map_err(map_renderer_error)
}

fn map_renderer_error(err: PdfRendererError) -> ApplicationError {
    if err == PdfRendererError::PrintOverflow {
        ApplicationError::UnprocessableEntity(
            "Resume content exceeds one print page; retry with print_projects or print_experiences caps".to_string(),
        )
    } else if err.is_service_unavailable() {
        ApplicationError::ServiceUnavailable
    } else {
        ApplicationError::Internal(err.message().to_string())
    }
}

fn process_limiter() -> &'static RenderLimiter {
    static LIMITER: OnceLock<RenderLimiter> = OnceLock::new();
    LIMITER.get_or_init(RenderLimiter::new)
}

#[derive(Clone)]
struct RenderLimiter {
    waiting: Arc<Semaphore>,
    inflight: Arc<Semaphore>,
}

impl RenderLimiter {
    fn new() -> Self {
        RenderLimiter {
            waiting: Arc::new(Semaphore::new(WAITING_RENDER_SLOTS)),
            inflight: Arc::new(Semaphore::new(INFLIGHT_RENDER_SLOTS)),
        }
    }

    async fn acquire(&self) -> Result<RenderPermit, ApplicationError> {
        let waiting_permit = self
            .waiting
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApplicationError::ServiceUnavailable)?;
        let inflight = self
            .inflight
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ApplicationError::Internal("PDF render queue closed".to_string()))?;
        drop(waiting_permit);
        Ok(RenderPermit {
            _inflight: inflight,
        })
    }
}

struct RenderPermit {
    _inflight: OwnedSemaphorePermit,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    async fn wait_for_waiting_permits(limiter: &RenderLimiter, expected: usize) {
        for _ in 0..100 {
            if limiter.waiting.available_permits() == expected {
                return;
            }
            rocket::tokio::task::yield_now().await;
        }
        panic!(
            "waiting permits did not reach {}: {}",
            expected,
            limiter.waiting.available_permits()
        );
    }


    fn test_envelope(profile_image_url: Option<&str>) -> ResumeDocumentEnvelope {
        serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "generator": "projects_backend_database",
            "document": {
                "resume": {
                    "id": 0,
                    "name": "t",
                    "profile_image_url": profile_image_url,
                    "location": null,
                    "email": "t@example.com",
                    "github_url": null,
                    "mobile_number": null,
                    "executive_summary": null,
                    "visibility": "public",
                    "video": null
                },
                "education": [],
                "education_key_points": {},
                "skills": [],
                "work_experiences": [],
                "work_experience_key_points": {},
                "portfolio_projects": [],
                "portfolio_key_points": {},
                "portfolio_technologies": {},
                "languages": [],
                "frameworks": {}
            }
        }))
        .expect("test envelope")
    }

    #[tokio::test]
    async fn render_limiter_allows_one_inflight_plus_four_waiting() {
        let limiter = RenderLimiter::new();
        let first = limiter.acquire().await.expect("first render permit");
        let mut handles = Vec::new();
        for _ in 0..4 {
            let limiter = limiter.clone();
            handles.push(rocket::tokio::spawn(async move { limiter.acquire().await }));
        }

        wait_for_waiting_permits(&limiter, 0).await;
        assert_eq!(limiter.inflight.available_permits(), 0);
        assert!(handles.iter().all(|handle| !handle.is_finished()));

        drop(first);
        for handle in handles {
            handle.await.expect("queue task").expect("waiting permit");
        }
        assert_eq!(limiter.waiting.available_permits(), WAITING_RENDER_SLOTS);
        assert_eq!(limiter.inflight.available_permits(), INFLIGHT_RENDER_SLOTS);
    }

    #[tokio::test]
    async fn render_limiter_rejects_fifth_waiting_request_immediately() {
        let limiter = RenderLimiter::new();
        let first = limiter.acquire().await.expect("first render permit");
        let mut held = Vec::new();
        for _ in 0..4 {
            let limiter = limiter.clone();
            held.push(rocket::tokio::spawn(async move { limiter.acquire().await }));
        }
        wait_for_waiting_permits(&limiter, 0).await;

        assert!(matches!(
            limiter.acquire().await,
            Err(ApplicationError::ServiceUnavailable)
        ));

        drop(first);
        for handle in held {
            handle.await.expect("queue task").expect("waiting permit");
        }
    }

    #[tokio::test]
    async fn render_limiter_excludes_inflight_from_waiting_count() {
        let limiter = RenderLimiter::new();
        let first = limiter.acquire().await.expect("first render permit");

        assert_eq!(limiter.inflight.available_permits(), 0);
        assert_eq!(limiter.waiting.available_permits(), WAITING_RENDER_SLOTS);

        drop(first);
    }

    #[tokio::test]
    async fn render_limiter_permit_released_after_renderer_failure() {
        let unique = format!(
            "pdf-renderer-exit2-{}-{}.js",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        );
        let script = std::env::temp_dir().join(unique);
        fs::write(&script, "process.exit(2);\n").expect("write failing renderer");
        let limiter = RenderLimiter::new();

        let result = render_document_prevalidated(
            script.clone(),
            test_envelope(None),
            PdfPrintCaps::default(),
            &limiter,
        )
        .await;

        assert!(matches!(result, Err(ApplicationError::Internal(_))));
        assert_eq!(limiter.waiting.available_permits(), WAITING_RENDER_SLOTS);
        assert_eq!(limiter.inflight.available_permits(), INFLIGHT_RENDER_SLOTS);
        let _ = fs::remove_file(script);
    }
}
