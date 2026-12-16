#[macro_use]
extern crate rocket;

use crate::route_handlers::api_playground::mount_api_playground;
use crate::route_handlers::frontend_resume_editor_svelte::mount_frontend_resume_editor_svelte;
use shared::node_config::NodeConfig;
use utoipa::OpenApi;

pub mod auth;
pub mod catchers;
pub mod error;
pub mod llm;
pub mod openapi;
pub mod query_scan;
pub mod realtime;
pub mod route_handlers;
pub mod ws_handler;

use std::path::PathBuf;
use std::sync::{Arc, Once};
use std::time::SystemTime;

use route_handlers::resume::*;

static LOG_INIT: Once = Once::new();

fn parse_level_filter(raw: &str) -> log::LevelFilter {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => log::LevelFilter::Off,
        "error" => log::LevelFilter::Error,
        "warn" | "warning" | "critical" => log::LevelFilter::Warn,
        "info" | "normal" => log::LevelFilter::Info,
        "debug" => log::LevelFilter::Debug,
        "trace" => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    }
}

fn log_level_from_env() -> log::LevelFilter {
    if let Ok(v) = std::env::var("RUST_LOG") {
        return parse_level_filter(&v);
    }

    if let Ok(v) = std::env::var("ROCKET_LOG_LEVEL") {
        return match v.to_ascii_lowercase().as_str() {
            "off" => log::LevelFilter::Off,
            "critical" => log::LevelFilter::Warn,
            "normal" => log::LevelFilter::Info,
            "debug" => log::LevelFilter::Debug,
            _ => log::LevelFilter::Info,
        };
    }

    log::LevelFilter::Info
}

pub fn init_logging() {
    LOG_INIT.call_once(|| {
        let level = log_level_from_env();

        let exe_dir: PathBuf = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|parent| parent.to_path_buf()))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let timestamp = humantime::format_rfc3339_seconds(SystemTime::now());
        let log_path = exe_dir.join(format!("server-{}.log", timestamp));
        println!("Log path: {}", log_path.display());

        let stdout_dispatch = fern::Dispatch::new()
            .format(|out, message, record| {
                out.finish(format_args!(
                    "[{} {}] {}",
                    humantime::format_rfc3339_seconds(SystemTime::now()),
                    record.level(),
                    message
                ))
            })
            .chain(std::io::stdout());

        let mut dispatch = fern::Dispatch::new().level(level).chain(stdout_dispatch);

        match fern::log_file(&log_path) {
            Ok(file) => {
                let file_dispatch = fern::Dispatch::new()
                    .format(|out, message, record| {
                        let msg = message.to_string();
                        let stripped = strip_ansi_escapes::strip(&msg);
                        out.finish(format_args!(
                            "[{} {}] {}",
                            humantime::format_rfc3339_seconds(SystemTime::now()),
                            record.level(),
                            String::from_utf8_lossy(&stripped)
                        ))
                    })
                    .chain(file);

                dispatch = dispatch.chain(file_dispatch);
            }
            Err(err) => {
                eprintln!(
                    "Failed to create log file at {}: {}",
                    log_path.display(),
                    err
                );
            }
        };

        let _ = dispatch.apply();
    });
}

pub fn build_rocket(node_cfg: NodeConfig) -> rocket::Rocket<rocket::Build> {
    build_rocket_with_hub(realtime::Hub::new(), node_cfg)
}

pub fn build_rocket_with_hub(
    hub: realtime::Hub,
    node_cfg: NodeConfig,
) -> rocket::Rocket<rocket::Build> {
    let api_key = std::env::var("GEMINI_API_KEY").ok();
    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-3.5-flash".to_string());
    let llm_client: Arc<dyn application::llm::LlmClient + Send + Sync> =
        Arc::new(llm::GeminiClient::new(api_key, model));
    build_rocket_with_llm_client(hub, node_cfg, llm_client)
}

pub fn build_rocket_with_llm_client(
    hub: realtime::Hub,
    node_cfg: NodeConfig,
    llm_client: Arc<dyn application::llm::LlmClient + Send + Sync>,
) -> rocket::Rocket<rocket::Build> {
    let allowed_origins = rocket_cors::AllowedOrigins::all();

    let cors = rocket_cors::CorsOptions {
        allowed_origins,
        allowed_methods: vec![
            rocket::http::Method::Get,
            rocket::http::Method::Post,
            rocket::http::Method::Put,
            rocket::http::Method::Delete,
        ]
        .into_iter()
        .map(From::from)
        .collect(),
        allowed_headers: rocket_cors::AllowedHeaders::all(),
        allow_credentials: true,
        ..Default::default()
    }
    .to_cors()
    .unwrap();

    let rocket = rocket::build()
        .attach(cors)
        .manage(hub)
        .manage(node_cfg)
        .manage(llm_client)
        .mount(
            "/api",
            routes![
                auth_handler::register_handler,
                auth_handler::login_handler,
                auth_handler::me_handler,
                auth_handler::logout_handler,
                token_handler::mint_token_handler,
                token_handler::list_tokens_handler,
                token_handler::revoke_token_handler,
                ws_handler::ws_handler,
                resume_handler::list_resumes_handler,
                resume_handler::list_resume_handler,
                resume_handler::create_resume_handler,
                resume_handler::update_resume_handler,
                resume_handler::delete_resume_handler,
                variant_handler::create_variant_handler,
                variant_handler::list_variants_handler,
                revision_handler::list_revisions_handler,
                revision_handler::load_revision_handler,
                revision_handler::revision_diff_handler,
                revision_handler::restore_revision_handler,
                markdown_handler::export_resume_markdown,
                pdf_handler::export_resume_pdf_handler,
                markdown_handler::import_resume_markdown,
                markdown_handler::import_resume_markdown_into,
                markdown_handler::validate_resume_markdown,
                markdown_handler::convert_resume_markdown,
                markdown_handler::get_markdown_format,
                markdown_handler::resume_document_schema,
                skills_handler::list_skills_handler,
                skills_handler::create_skill_handler,
                skills_handler::update_skill_handler,
                skills_handler::delete_skill_handler,
                languages_handler::list_languages_handler,
                languages_handler::create_language_handler,
                languages_handler::update_language_handler,
                languages_handler::delete_language_handler,
                frameworks_handler::list_frameworks_handler,
                frameworks_handler::create_framework_handler,
                frameworks_handler::update_framework_handler,
                frameworks_handler::delete_framework_handler,
                education_handler::list_educations_handler,
                education_handler::create_education_handler,
                education_handler::update_education_handler,
                education_handler::delete_education_handler,
                education_handler::list_education_key_points_handler,
                education_handler::create_education_key_point_handler,
                education_handler::update_education_key_point_handler,
                education_handler::delete_education_key_point_handler,
                work_experiences_handler::list_work_experiences_handler,
                work_experiences_handler::create_work_experience_handler,
                work_experiences_handler::update_work_experience_handler,
                work_experiences_handler::delete_work_experience_handler,
                work_experiences_handler::list_work_experience_key_points_handler,
                work_experiences_handler::create_work_experience_key_point_handler,
                work_experiences_handler::update_work_experience_key_point_handler,
                work_experiences_handler::delete_work_experience_key_point_handler,
                portfolio_projects_handler::list_portfolio_projects_handler,
                portfolio_projects_handler::create_portfolio_project_handler,
                portfolio_projects_handler::update_portfolio_project_handler,
                portfolio_projects_handler::delete_portfolio_project_handler,
                portfolio_projects_handler::list_portfolio_key_points_handler,
                portfolio_projects_handler::create_portfolio_key_point_handler,
                portfolio_projects_handler::update_portfolio_key_point_handler,
                portfolio_projects_handler::delete_portfolio_key_point_handler,
                portfolio_projects_handler::list_portfolio_technologies_handler,
                portfolio_projects_handler::create_portfolio_technology_handler,
                portfolio_projects_handler::update_portfolio_technology_handler,
                portfolio_projects_handler::delete_portfolio_technology_handler,
                llm::generate_handler,
            ],
        )
        .register(
            "/api",
            catchers![
                catchers::bad_request,
                catchers::unauthorized,
                catchers::payload_too_large,
                catchers::unsupported_media_type,
                catchers::unprocessable_entity,
                catchers::internal_error,
            ],
        )
        .mount(
            "/",
            utoipa_swagger_ui::SwaggerUi::new("/api/docs/<_..>")
                .url("/api/openapi.json", openapi::ApiDoc::openapi()),
        );

    let rocket = mount_api_playground(rocket);
    mount_frontend_resume_editor_svelte(rocket)
}
