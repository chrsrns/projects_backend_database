use rocket::http::{ContentType, Status};
use rocket::local::asynchronous::Client as AsyncClient;
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

mod support;

static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(prefix: &str) -> Self {
        let unique = format!(
            "{}.{}.{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos(),
            TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(format!("pdf-export-test-{}-{}", prefix, unique));
        fs::create_dir_all(&path).expect("create test temp dir");
        TestDir { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct PdfEnvGuard {
    old_renderer: Option<OsString>,
    old_path: Option<OsString>,
    old_secret: Option<OsString>,
    path_changed: bool,
    _lock: MutexGuard<'static, ()>,
}

impl PdfEnvGuard {
    fn new(renderer: Option<&Path>) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let old_renderer = std::env::var_os("CSS_RESUME_RENDERER_PATH");
        let old_path = std::env::var_os("PATH");
        let old_secret = std::env::var_os("PDF_TEST_SECRET");
        unsafe {
            match renderer {
                Some(path) => std::env::set_var("CSS_RESUME_RENDERER_PATH", path),
                None => std::env::remove_var("CSS_RESUME_RENDERER_PATH"),
            }
            std::env::set_var("PDF_TEST_SECRET", "pdf-secret-parent-value");
        }
        PdfEnvGuard {
            old_renderer,
            old_path,
            old_secret,
            path_changed: false,
            _lock: lock,
        }
    }

    fn hide_node(&mut self, hidden_dir: &Path) {
        unsafe {
            std::env::set_var("PATH", hidden_dir);
        }
        self.path_changed = true;
    }
}

impl Drop for PdfEnvGuard {
    fn drop(&mut self) {
        unsafe {
            restore_env("CSS_RESUME_RENDERER_PATH", self.old_renderer.clone());
            if self.path_changed {
                restore_env("PATH", self.old_path.clone());
            }
            restore_env("PDF_TEST_SECRET", self.old_secret.clone());
        }
    }
}

unsafe fn restore_env(key: &str, value: Option<OsString>) {
    unsafe {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
}

fn js_string(value: &Path) -> String {
    serde_json::to_string(&value.to_string_lossy()).expect("json path string")
}

#[allow(clippy::too_many_arguments)]
fn mock_script(mode: &str, capture: &Path, events: &Path, release: &Path) -> String {
    let capture = js_string(capture);
    let events = js_string(events);
    let release = js_string(release);
    let mode = serde_json::to_string(mode).expect("json mode string");
    format!(
        r#"
const fs = require('fs');
const path = require('path');
const childProcess = require('child_process');
const mode = {mode};
const capturePath = {capture};
const eventsPath = {events};
const releasePath = {release};
const argv = process.argv.slice(2);
const inputPath = argv[argv.indexOf('--json') + 1];
const outputPath = argv[argv.indexOf('--out') + 1];
function modeOf(file) {{
  try {{ return (fs.statSync(file).mode & 0o777).toString(8); }} catch (_) {{ return null; }}
}}
function event(type) {{
  try {{ fs.appendFileSync(eventsPath, JSON.stringify({{ type, pid: process.pid, at: Date.now() }}) + '\n'); }} catch (_) {{}}
}}
const inputText = fs.readFileSync(inputPath, 'utf8');
const capture = {{
  argv,
  inputPath,
  outputPath,
  tempDir: path.dirname(inputPath),
  inputMode: modeOf(inputPath),
  outputModeBefore: modeOf(outputPath),
  tempDirMode: modeOf(path.dirname(inputPath)),
  inputJson: JSON.parse(inputText),
  env: {{
    DATABASE_URL: process.env.DATABASE_URL ?? null,
    GEMINI_API_KEY: process.env.GEMINI_API_KEY ?? null,
    PDF_TEST_SECRET: process.env.PDF_TEST_SECRET ?? null,
    keys: Object.keys(process.env).sort()
  }},
  grandchildPid: null
}};
if (mode === 'grandchild-hang') {{
  const child = childProcess.spawn(process.execPath, ['-e', 'setInterval(() => {{}}, 1000)'], {{ stdio: 'ignore' }});
  capture.grandchildPid = child.pid;
}}
fs.writeFileSync(capturePath, JSON.stringify(capture, null, 2));
event('start');
if (mode === 'noisy-success') {{
  const noise = 'x'.repeat(1024 * 1024);
  process.stdout.write(noise);
  process.stderr.write(noise);
}}
if (mode === 'wait') {{
  fs.writeFileSync(path.join(path.dirname(eventsPath), 'renderer-started'), 'started');
  const timer = setInterval(() => {{
    if (fs.existsSync(releasePath)) {{
      clearInterval(timer);
      fs.writeFileSync(outputPath, '%PDF-mock');
      event('end');
      process.exit(0);
    }}
  }}, 10);
}} else if (mode === 'hang' || mode === 'grandchild-hang') {{
  setInterval(() => {{}}, 1000);
}} else if (mode === 'exit69') {{
  process.exit(69);
}} else if (mode === 'exit70') {{
  process.exit(70);
}} else if (mode === 'exit2') {{
  process.exit(2);
}} else if (mode === 'missing-output') {{
  process.exit(0);
}} else if (mode === 'invalid-output') {{
  fs.writeFileSync(outputPath, 'not-a-pdf');
  process.exit(0);
}} else if (mode === 'oversize-output') {{
  fs.truncateSync(outputPath, 32 * 1024 * 1024 + 1);
  process.exit(0);
}} else if (mode === 'directory-output') {{
  fs.unlinkSync(outputPath);
  fs.mkdirSync(outputPath);
  process.exit(0);
}} else {{
  fs.writeFileSync(outputPath, '%PDF-mock');
  event('end');
  process.exit(0);
}}
"#
    )
}

struct MockRenderer {
    _dir: TestDir,
    script: PathBuf,
    capture: PathBuf,
    events: PathBuf,
    release: PathBuf,
}

impl MockRenderer {
    fn install(mode: &str) -> (PdfEnvGuard, Self) {
        let dir = TestDir::new(mode);
        let script = dir.path().join("mock-renderer.js");
        let capture = dir.path().join("capture.json");
        let events = dir.path().join("events.log");
        let release = dir.path().join("release-render");
        fs::write(&script, mock_script(mode, &capture, &events, &release))
            .expect("write mock renderer");
        let guard = PdfEnvGuard::new(Some(&script));
        (
            guard,
            MockRenderer {
                _dir: dir,
                script,
                capture,
                events,
                release,
            },
        )
    }

    fn capture_json(&self) -> Value {
        let body = fs::read_to_string(&self.capture).expect("mock capture json");
        serde_json::from_str(&body).expect("parse mock capture json")
    }

    fn invoked(&self) -> bool {
        self.capture.exists()
    }

    fn start_count(&self) -> usize {
        fs::read_to_string(&self.events)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("\"type\":\"start\""))
            .count()
    }
}

fn create_resume(fixture: &support::Fixture, name: &str, visibility: &str) -> uuid::Uuid {
    create_resume_with_image(fixture, name, visibility, Value::Null)
}

fn create_resume_with_image(
    fixture: &support::Fixture,
    name: &str,
    visibility: &str,
    profile_image_url: Value,
) -> uuid::Uuid {
    let payload = serde_json::json!({
        "name": name,
        "profile_image_url": profile_image_url,
        "location": "Test Location",
        "email": support::unique_email("pdf.export"),
        "github_url": null,
        "mobile_number": null,
        "visibility": visibility
    });
    let response = fixture
        .client()
        .post("/api/new_resume")
        .header(fixture.auth_header())
        .header(ContentType::JSON)
        .body(payload.to_string())
        .dispatch();
    assert_eq!(response.status(), Status::Created);
    let body: Value =
        serde_json::from_str(&response.into_string().expect("create body")).expect("create json");
    support::resume_uuid(&body["body"]["id"])
}

fn post_json(fixture: &support::Fixture, path: String, payload: Value) -> Value {
    let response = fixture
        .client()
        .post(path)
        .header(fixture.auth_header())
        .header(ContentType::JSON)
        .body(payload.to_string())
        .dispatch();
    assert_eq!(response.status(), Status::Created);
    serde_json::from_str(&response.into_string().expect("post body")).expect("post json")
}

fn put_json(fixture: &support::Fixture, path: String, payload: Value) -> Value {
    let response = fixture
        .client()
        .put(path)
        .header(fixture.auth_header())
        .header(ContentType::JSON)
        .body(payload.to_string())
        .dispatch();
    assert_eq!(response.status(), Status::Ok);
    serde_json::from_str(&response.into_string().expect("put body")).expect("put json")
}

fn response_id(body: &Value) -> i64 {
    body["body"]["id"].as_i64().expect("numeric id")
}

fn create_education(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    stage: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!("/api/resume/{}/education", resume_id),
        serde_json::json!({
            "education_stage": stage,
            "institution_name": format!("{} University", stage),
            "degree": "BS",
            "start_date": "2020-09",
            "end_date": "2024-05",
            "description": format!("{} description", stage),
            "display_order": display_order
        }),
    );
    response_id(&body)
}

fn create_education_key_point(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    education_id: i64,
    text: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!(
            "/api/resume/{}/education/{}/key_points",
            resume_id, education_id
        ),
        serde_json::json!({ "key_point": text, "display_order": display_order }),
    );
    response_id(&body)
}

fn create_work(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    title: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!("/api/resume/{}/work_experiences", resume_id),
        serde_json::json!({
            "job_title": title,
            "company_name": format!("{} Corp", title),
            "start_date": "2020-01",
            "end_date": null,
            "description": format!("{} description", title),
            "display_order": display_order
        }),
    );
    response_id(&body)
}

fn create_work_key_point(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    work_id: i64,
    text: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!(
            "/api/resume/{}/work_experiences/{}/key_points",
            resume_id, work_id
        ),
        serde_json::json!({ "key_point": text, "display_order": display_order }),
    );
    response_id(&body)
}

fn create_project(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    name: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!("/api/resume/{}/portfolio_projects", resume_id),
        serde_json::json!({
            "project_name": name,
            "image_url": null,
            "project_link": null,
            "source_code_link": null,
            "video_url": null,
            "description": format!("{} description", name),
            "display_order": display_order
        }),
    );
    response_id(&body)
}

fn create_project_key_point(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    project_id: i64,
    text: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!(
            "/api/resume/{}/portfolio_projects/{}/key_points",
            resume_id, project_id
        ),
        serde_json::json!({ "key_point": text, "display_order": display_order }),
    );
    response_id(&body)
}

fn create_project_technology(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    project_id: i64,
    name: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!(
            "/api/resume/{}/portfolio_projects/{}/technologies",
            resume_id, project_id
        ),
        serde_json::json!({ "technology_name": name, "display_order": display_order }),
    );
    response_id(&body)
}

fn create_skill(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    name: &str,
    display_order: Option<i32>,
) {
    post_json(
        fixture,
        format!("/api/resume/{}/skills", resume_id),
        serde_json::json!({
            "skill_name": name,
            "confidence_percentage": 80,
            "display_order": display_order
        }),
    );
}

fn create_language(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    name: &str,
    display_order: Option<i32>,
) -> i64 {
    let body = post_json(
        fixture,
        format!("/api/resume/{}/languages", resume_id),
        serde_json::json!({ "language_name": name, "display_order": display_order }),
    );
    response_id(&body)
}

fn create_framework(
    fixture: &support::Fixture,
    resume_id: uuid::Uuid,
    language_id: i64,
    name: &str,
    display_order: Option<i32>,
) {
    post_json(
        fixture,
        format!(
            "/api/resume/{}/languages/{}/frameworks",
            resume_id, language_id
        ),
        serde_json::json!({ "framework_name": name, "display_order": display_order }),
    );
}

fn export_pdf<'a>(
    fixture: &'a support::Fixture,
    resume_id: uuid::Uuid,
    bearer: Option<&str>,
) -> rocket::local::blocking::LocalResponse<'a> {
    export_pdf_with_query(fixture, resume_id, bearer, "")
}

fn export_pdf_with_query<'a>(
    fixture: &'a support::Fixture,
    resume_id: uuid::Uuid,
    bearer: Option<&str>,
    query: &str,
) -> rocket::local::blocking::LocalResponse<'a> {
    let request = fixture
        .client()
        .get(format!("/api/resume/{}/export/pdf{}", resume_id, query));
    let request = match bearer {
        Some(token) => request.header(support::auth_header(token)),
        None => request,
    };
    request.dispatch()
}

fn assert_ids_are_contiguous(rows: &Value, label: &str) {
    let ids: Vec<i64> = rows
        .as_array()
        .unwrap_or_else(|| panic!("{} rows array", label))
        .iter()
        .map(|row| row["id"].as_i64().expect("row id"))
        .collect();
    let expected: Vec<i64> = (1..=ids.len() as i64).collect();
    assert_eq!(ids, expected, "{} ids are contiguous positions", label);
}

fn assert_no_inactive_rows(rows: &Value, label: &str) {
    for row in rows
        .as_array()
        .unwrap_or_else(|| panic!("{} rows array", label))
    {
        assert_eq!(
            row["active"].as_bool(),
            Some(true),
            "{} inactive row reached renderer input",
            label
        );
    }
}

#[test]
fn malformed_pdf_id_is_422_before_renderer_configuration() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_001);

    let response = fixture
        .client()
        .get("/api/resume/not-a-uuid/export/pdf")
        .dispatch();

    assert_eq!(response.status(), Status::UnprocessableEntity);
    let body: Value =
        serde_json::from_str(&response.into_string().expect("422 body")).expect("422 json");
    assert_eq!(body["body"].as_str(), Some("Unprocessable entity"));
    assert!(!mock.invoked(), "renderer must not run for malformed id");
}

#[test]
fn pdf_export_access_matrix_matches_markdown_export() {
    let mut fixture = support::Fixture::new(9_226_002);
    let other = support::register_and_login(fixture.client(), "pdf.other");
    fixture.track_user_id(other.user_id);
    fixture.track_session_id(other.token.clone());

    let public_id = create_resume(&fixture, "Pdf Public", "public");
    let unlisted_id = create_resume(&fixture, "Pdf Unlisted", "unlisted");
    let private_id = create_resume(&fixture, "Pdf Private", "private");
    fixture.track_resume_id(public_id);
    fixture.track_resume_id(unlisted_id);
    fixture.track_resume_id(private_id);
    let (_guard, _mock) = MockRenderer::install("success");

    assert_eq!(
        export_pdf(&fixture, public_id, None).status(),
        Status::Ok,
        "public anonymous"
    );
    assert_eq!(
        export_pdf(&fixture, unlisted_id, None).status(),
        Status::Ok,
        "unlisted anonymous"
    );
    assert_eq!(
        export_pdf(&fixture, private_id, None).status(),
        Status::NotFound,
        "private anonymous"
    );
    assert_eq!(
        export_pdf(&fixture, private_id, Some(&other.token)).status(),
        Status::NotFound,
        "private non-owner"
    );
    assert_eq!(
        export_pdf(&fixture, private_id, Some(fixture.auth_token())).status(),
        Status::Ok,
        "private owner"
    );
}

#[test]
fn invisible_resume_404_precedes_broken_renderer_config() {
    let mut fixture = support::Fixture::new(9_226_003);
    let private_id = create_resume(&fixture, "Hidden Pdf", "private");
    fixture.track_resume_id(private_id);
    let (_guard, mock) = MockRenderer::install("exit2");

    assert_eq!(
        export_pdf(&fixture, private_id, None).status(),
        Status::NotFound
    );
    assert_eq!(
        export_pdf(&fixture, uuid::Uuid::new_v4(), None).status(),
        Status::NotFound
    );
    assert!(
        !mock.invoked(),
        "invisible or absent resumes return before renderer invocation"
    );
}

#[test]
fn expired_or_malformed_bearer_keeps_anonymous_pdf_access() {
    let mut fixture = support::Fixture::new(9_226_004);
    let resume_id = create_resume(&fixture, "Token Optional Pdf", "public");
    fixture.track_resume_id(resume_id);
    let expired = fixture.auth_token().to_string();
    fixture.expire_session(&expired);
    let (_guard, _mock) = MockRenderer::install("success");

    assert_eq!(
        export_pdf(&fixture, resume_id, Some(&expired)).status(),
        Status::Ok,
        "expired bearer keeps anonymous public access"
    );
    assert_eq!(
        export_pdf(&fixture, resume_id, Some("not-a-uuid")).status(),
        Status::Ok,
        "malformed bearer keeps anonymous public access"
    );
}

#[test]
fn successful_pdf_export_has_pdf_type_magic_and_attachment_filename() {
    let mut fixture = support::Fixture::new(9_226_005);
    let resume_id = create_resume(&fixture, "Senior Backend Resume", "public");
    fixture.track_resume_id(resume_id);
    let (_guard, mock) = MockRenderer::install("success");

    let response = export_pdf(&fixture, resume_id, None);

    assert_eq!(response.status(), Status::Ok);
    assert_eq!(
        response
            .content_type()
            .map(|ct: ContentType| ct.to_string()),
        Some("application/pdf".to_string())
    );
    assert_eq!(
        response.headers().get_one("Content-Disposition"),
        Some("attachment; filename=\"senior-backend-resume.pdf\"")
    );
    let body = response.into_bytes().expect("pdf bytes");
    assert!(body.starts_with(b"%PDF-"));
    assert!(mock.invoked());
}

#[test]
fn pdf_filename_sanitization_is_deterministic_ascii_kebab() {
    let mut fixture = support::Fixture::new(9_226_006);
    let (_guard, _mock) = MockRenderer::install("success");
    let cases = [
        ("  My Résumé—Dev  ", "my-rsumdev.pdf"),
        ("A__B -- C", "a-b-c.pdf"),
        ("!!!", ""),
    ];

    for (index, (name, expected_file)) in cases.iter().enumerate() {
        let resume_id = create_resume(&fixture, name, "public");
        fixture.track_resume_id(resume_id);
        let response = export_pdf(&fixture, resume_id, None);
        assert_eq!(response.status(), Status::Ok, "case {}", index);
        let disposition = response
            .headers()
            .get_one("Content-Disposition")
            .expect("content disposition")
            .to_string();
        let expected = if expected_file.is_empty() {
            format!("attachment; filename=\"resume-{}.pdf\"", resume_id)
        } else {
            format!("attachment; filename=\"{}\"", expected_file)
        };
        assert_eq!(disposition, expected, "case {}", index);
    }
}

#[test]
fn renderer_input_filters_inactive_rows_and_mints_deterministic_document_ids() {
    let mut fixture = support::Fixture::new(9_226_007);
    let resume_id = create_resume(&fixture, "Assembly Pdf", "public");
    fixture.track_resume_id(resume_id);

    let edu_zero = create_education(&fixture, resume_id, "edu zero", None);
    let edu_inactive = create_education(&fixture, resume_id, "edu inactive", Some(1));
    let _edu_late = create_education(&fixture, resume_id, "edu late", Some(5));
    create_education_key_point(&fixture, resume_id, edu_zero, "edu active kp", None);
    let edu_kp_inactive =
        create_education_key_point(&fixture, resume_id, edu_zero, "edu inactive kp", Some(2));
    create_education_key_point(&fixture, resume_id, edu_inactive, "edu orphan kp", Some(1));
    put_json(
        &fixture,
        format!("/api/education/{}", edu_inactive),
        serde_json::json!({ "active": false }),
    );
    put_json(
        &fixture,
        format!("/api/education_key_points/{}", edu_kp_inactive),
        serde_json::json!({ "active": false }),
    );

    let work_zero = create_work(&fixture, resume_id, "work zero", None);
    let work_inactive = create_work(&fixture, resume_id, "work inactive", Some(1));
    create_work_key_point(&fixture, resume_id, work_zero, "work active kp", None);
    create_work_key_point(
        &fixture,
        resume_id,
        work_inactive,
        "work orphan kp",
        Some(1),
    );
    put_json(
        &fixture,
        format!("/api/work_experiences/{}", work_inactive),
        serde_json::json!({ "active": false }),
    );

    let project_zero = create_project(&fixture, resume_id, "project zero", None);
    let project_inactive = create_project(&fixture, resume_id, "project inactive", Some(1));
    create_project_key_point(&fixture, resume_id, project_zero, "project active kp", None);
    create_project_key_point(
        &fixture,
        resume_id,
        project_inactive,
        "project orphan kp",
        Some(1),
    );
    create_project_technology(&fixture, resume_id, project_zero, "Rust", None);
    create_project_technology(
        &fixture,
        resume_id,
        project_inactive,
        " orphaned-tech",
        Some(1),
    );
    put_json(
        &fixture,
        format!("/api/portfolio_projects/{}", project_inactive),
        serde_json::json!({ "active": false }),
    );

    create_skill(&fixture, resume_id, "skill late", Some(5));
    create_skill(&fixture, resume_id, "skill zero", None);
    create_skill(&fixture, resume_id, "skill one", Some(1));
    let lang_late = create_language(&fixture, resume_id, "lang late", Some(5));
    let lang_zero = create_language(&fixture, resume_id, "lang zero", None);
    create_framework(&fixture, resume_id, lang_late, "framework late", Some(5));
    create_framework(&fixture, resume_id, lang_zero, "framework zero", None);

    let (_guard, mock) = MockRenderer::install("success");
    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    let capture = mock.capture_json();
    let envelope = &capture["inputJson"];
    assert_eq!(envelope["schema_version"].as_i64(), Some(2));
    assert_eq!(
        envelope["generator"].as_str(),
        Some("projects_backend_database")
    );
    let document = &envelope["document"];
    assert_eq!(document["resume"]["id"].as_i64(), Some(0));

    for key in [
        "education",
        "skills",
        "work_experiences",
        "portfolio_projects",
        "languages",
    ] {
        assert_ids_are_contiguous(&document[key], key);
        for row in document[key].as_array().expect("rows") {
            assert_eq!(row["resume_id"].as_i64(), Some(0), "{} resume id", key);
        }
    }
    for key in ["education", "work_experiences", "portfolio_projects"] {
        assert_no_inactive_rows(&document[key], key);
    }

    let document_text = serde_json::to_string(document).expect("document text");
    for forbidden in [
        "edu inactive",
        "edu inactive kp",
        "edu orphan kp",
        "work inactive",
        "work orphan kp",
        "project inactive",
        "project orphan kp",
        "orphaned-tech",
    ] {
        assert!(
            !document_text.contains(forbidden),
            "inactive row leaked: {}",
            forbidden
        );
    }

    let education = document["education"].as_array().expect("education rows");
    assert_eq!(education[0]["education_stage"].as_str(), Some("edu zero"));
    assert_eq!(education[1]["education_stage"].as_str(), Some("edu late"));
    let edu_zero_id = education[0]["id"].as_i64().expect("edu minted id");
    let edu_key_points = document["education_key_points"]
        .as_object()
        .expect("education key point map");
    assert!(edu_key_points.contains_key(&edu_zero_id.to_string()));
    assert!(!edu_key_points.contains_key("3"));
    let skills: Vec<&str> = document["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|row| row["skill_name"].as_str().expect("skill name"))
        .collect();
    assert_eq!(skills, vec!["skill zero", "skill one", "skill late"]);
}

#[test]
fn base_and_variant_resume_ids_use_same_pdf_contract_without_variant_metadata() {
    let mut fixture = support::Fixture::new(9_226_008);
    let base_id = create_resume(&fixture, "Variant Contract Pdf", "public");
    fixture.track_resume_id(base_id);
    let variant_body = post_json(
        &fixture,
        format!("/api/resume/{}/variants", base_id),
        serde_json::json!({
            "company_name": "Pdf Variant Company",
            "role_title": "Pdf Variant Role",
            "variant_label": "Pdf Variant Label",
            "job_description": "Pdf Variant Job Description",
            "visibility": "public"
        }),
    );
    let variant_id =
        uuid::Uuid::parse_str(variant_body["body"]["id"].as_str().expect("variant id"))
            .expect("variant uuid");
    fixture.track_resume_id(variant_id);
    let (_guard, mock) = MockRenderer::install("success");

    assert_eq!(export_pdf(&fixture, base_id, None).status(), Status::Ok);
    assert_eq!(export_pdf(&fixture, variant_id, None).status(), Status::Ok);
    let input_text = mock.capture_json()["inputJson"].to_string();
    for forbidden in [
        "Pdf Variant Company",
        "Pdf Variant Role",
        "Pdf Variant Label",
        "Pdf Variant Job Description",
        "company_name",
        "role_title",
        "variant_label",
        "job_description",
    ] {
        assert!(
            !input_text.contains(forbidden),
            "variant metadata leaked into renderer input: {}",
            forbidden
        );
    }
}

#[test]
fn renderer_exit_69_missing_config_and_missing_node_map_to_503() {
    let mut fixture = support::Fixture::new(9_226_009);
    let resume_id = create_resume(&fixture, "Renderer Unavailable Pdf", "public");
    fixture.track_resume_id(resume_id);

    {
        let (_guard, _mock) = MockRenderer::install("exit69");
        assert_eq!(
            export_pdf(&fixture, resume_id, None).status(),
            Status::ServiceUnavailable,
            "exit 69"
        );
    }
    {
        let _guard = PdfEnvGuard::new(None);
        assert_eq!(
            export_pdf(&fixture, resume_id, None).status(),
            Status::ServiceUnavailable,
            "missing config"
        );
    }
    {
        let hidden = TestDir::new("missing-node");
        let (mut guard, _mock) = MockRenderer::install("success");
        guard.hide_node(hidden.path());
        assert_eq!(
            export_pdf(&fixture, resume_id, None).status(),
            Status::ServiceUnavailable,
            "missing node"
        );
    }
}

#[test]
fn renderer_failure_and_output_failures_map_to_500() {
    let mut fixture = support::Fixture::new(9_226_010);
    let resume_id = create_resume(&fixture, "Renderer Failure Pdf", "public");
    fixture.track_resume_id(resume_id);

    for mode in [
        "exit2",
        "missing-output",
        "invalid-output",
        "directory-output",
        "oversize-output",
    ] {
        let (_guard, _mock) = MockRenderer::install(mode);
        assert_eq!(
            export_pdf(&fixture, resume_id, None).status(),
            Status::InternalServerError,
            "mode {}",
            mode
        );
    }
}

#[test]
fn mock_renderer_observes_private_temp_files_environment_and_cli_contract() {
    let mut fixture = support::Fixture::new(9_226_011);
    let resume_id = create_resume(&fixture, "Isolation Pdf", "public");
    fixture.track_resume_id(resume_id);
    let (_guard, mock) = MockRenderer::install("noisy-success");

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    let capture = mock.capture_json();
    assert_eq!(
        capture["argv"].as_array().expect("argv"),
        &vec![
            Value::from("--json"),
            Value::from(capture["inputPath"].as_str().expect("input path")),
            Value::from("--out"),
            Value::from(capture["outputPath"].as_str().expect("output path")),
        ]
    );
    assert_eq!(capture["inputMode"].as_str(), Some("600"));
    assert_eq!(capture["outputModeBefore"].as_str(), Some("600"));
    assert_eq!(capture["tempDirMode"].as_str(), Some("700"));
    assert!(capture["env"]["DATABASE_URL"].is_null());
    assert!(capture["env"]["GEMINI_API_KEY"].is_null());
    assert!(capture["env"]["PDF_TEST_SECRET"].is_null());
    let allowed = [
        "HOME",
        "PATH",
        "PLAYWRIGHT_BROWSERS_PATH",
        "TEMP",
        "TMP",
        "TMPDIR",
    ];
    for key in capture["env"]["keys"].as_array().expect("env keys") {
        let key = key.as_str().expect("env key");
        assert!(
            allowed.contains(&key),
            "unexpected renderer env key {}",
            key
        );
    }
    let temp_dir = capture["tempDir"].as_str().expect("temp dir").to_string();
    assert!(
        !Path::new(&temp_dir).exists(),
        "renderer temp dir removed after export"
    );
}

#[test]
fn pdf_renders_are_serialized_and_fifth_waiting_request_gets_503() {
    let mut fixture = support::Fixture::new(9_226_012);
    let resume_id = create_resume(&fixture, "Queue Pdf", "public");
    fixture.track_resume_id(resume_id);
    let (_guard, mock) = MockRenderer::install("wait");

    let runtime = rocket::tokio::runtime::Runtime::new().expect("tokio runtime");
    let client = runtime.block_on(async {
        Arc::new(
            AsyncClient::tracked(api::build_rocket(shared::node_config::NodeConfig {
                port: 53421,
            }))
            .await
            .expect("async rocket client"),
        )
    });
    let uri = format!("/api/resume/{}/export/pdf", resume_id);

    let statuses = runtime.block_on(async {
        let mut handles = Vec::new();
        for _ in 0..5 {
            let client = Arc::clone(&client);
            let uri = uri.clone();
            handles.push(rocket::tokio::spawn(async move {
                client.get(uri).dispatch().await.status()
            }));
        }

        for _ in 0..200 {
            if mock.start_count() >= 1 {
                break;
            }
            rocket::tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(mock.start_count(), 1, "first render should start alone");
        rocket::tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let overflow = client.get(uri.clone()).dispatch().await;
        assert_eq!(overflow.status(), Status::ServiceUnavailable);
        assert_eq!(
            mock.start_count(),
            1,
            "queue overflow returns before another renderer invocation"
        );

        fs::write(&mock.release, "release").expect("release mock renderer");
        let mut statuses = Vec::new();
        for handle in handles {
            statuses.push(handle.await.expect("pdf request task"));
        }
        statuses
    });

    assert_eq!(statuses.len(), 5);
    assert!(
        statuses.iter().all(|status| *status == Status::Ok),
        "first in-flight plus four waiting requests succeed: {:?}",
        statuses
    );

    let events: Vec<Value> = fs::read_to_string(&mock.events)
        .expect("renderer events")
        .lines()
        .map(|line| serde_json::from_str(line).expect("event json"))
        .collect();
    let mut intervals: Vec<(i64, i64)> = events
        .iter()
        .filter(|event| event["type"] == "start")
        .map(|start| {
            let end = events.iter().find(|event| {
                event["type"] == "end"
                    && event["pid"] == start["pid"]
                    && event["at"].as_i64() >= start["at"].as_i64()
            });
            (
                start["at"].as_i64().expect("start time"),
                end.and_then(|event| event["at"].as_i64())
                    .unwrap_or(i64::MAX),
            )
        })
        .collect();
    intervals.sort();
    for pair in intervals.windows(2) {
        assert!(
            pair[0].1 <= pair[1].0,
            "render intervals overlap: {:?}",
            intervals
        );
    }
}

#[test]
fn pdf_export_does_not_capture_revision_or_publish_resume_changed() {
    let mut fixture = support::Fixture::new(9_226_013);
    let resume_id = create_resume(&fixture, "Readonly Pdf", "public");
    fixture.track_resume_id(resume_id);
    let mut receiver = fixture.hub.subscribe(resume_id);

    let revisions_before = fixture
        .client()
        .get(format!("/api/resume/{}/revisions", resume_id))
        .header(fixture.auth_header())
        .dispatch();
    assert_eq!(revisions_before.status(), Status::Ok);
    let revisions_before: Value =
        serde_json::from_str(&revisions_before.into_string().expect("revisions body"))
            .expect("revisions json");

    let (_guard, _mock) = MockRenderer::install("success");
    let response = export_pdf(&fixture, resume_id, Some(fixture.auth_token()));
    assert_eq!(response.status(), Status::Ok);

    let revisions_after = fixture
        .client()
        .get(format!("/api/resume/{}/revisions", resume_id))
        .header(fixture.auth_header())
        .dispatch();
    assert_eq!(revisions_after.status(), Status::Ok);
    let revisions_after: Value =
        serde_json::from_str(&revisions_after.into_string().expect("revisions body"))
            .expect("revisions json");
    assert_eq!(revisions_before, revisions_after);
    assert!(
        receiver.try_recv().is_err(),
        "PDF export must not publish resume.changed"
    );
}

#[test]
fn valid_print_caps_are_forwarded_as_exact_renderer_cli_flags() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_050);
    let resume_id = create_resume(&fixture, "Cap Resume", "public");

    let response = export_pdf_with_query(
        &fixture,
        resume_id,
        None,
        "?print_projects=3&print_experiences=2",
    );
    assert_eq!(response.status(), Status::Ok);

    let capture = mock.capture_json();
    let argv: Vec<&str> = capture["argv"]
        .as_array()
        .expect("argv array")
        .iter()
        .map(|value| value.as_str().expect("argv string"))
        .collect();
    let projects_pos = argv
        .iter()
        .position(|arg| *arg == "--print-projects")
        .expect("--print-projects present");
    assert_eq!(argv[projects_pos + 1], "3");
    let experiences_pos = argv
        .iter()
        .position(|arg| *arg == "--print-experiences")
        .expect("--print-experiences present");
    assert_eq!(argv[experiences_pos + 1], "2");
}

#[test]
fn absent_print_caps_omit_renderer_cli_flags() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_051);
    let resume_id = create_resume(&fixture, "No Cap Resume", "public");

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);

    let capture = mock.capture_json();
    let argv: Vec<&str> = capture["argv"]
        .as_array()
        .expect("argv array")
        .iter()
        .map(|value| value.as_str().expect("argv string"))
        .collect();
    assert!(
        !argv.iter().any(|arg| arg.starts_with("--print-")),
        "no print flags without caller caps: {argv:?}"
    );
}

#[test]
fn partial_print_cap_passes_only_the_present_flag() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_052);
    let resume_id = create_resume(&fixture, "Partial Cap Resume", "public");

    let response = export_pdf_with_query(&fixture, resume_id, None, "?print_projects=5");
    assert_eq!(response.status(), Status::Ok);

    let capture = mock.capture_json();
    let argv: Vec<&str> = capture["argv"]
        .as_array()
        .expect("argv array")
        .iter()
        .map(|value| value.as_str().expect("argv string"))
        .collect();
    assert!(argv.iter().any(|arg| *arg == "--print-projects"));
    assert!(!argv.iter().any(|arg| *arg == "--print-experiences"));
}

#[test]
fn invalid_print_caps_return_400_before_access_and_renderer_work() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_053);
    let resume_id = create_resume(&fixture, "Invalid Cap Resume", "public");
    let missing_id = uuid::Uuid::new_v4();

    for query in [
        "?print_projects=0",
        "?print_projects=-1",
        "?print_projects=abc",
        "?print_experiences=0",
        "?print_experiences=-2",
        "?print_experiences=1.5",
        "?print_projects=2&print_projects=3",
        "?print_experiences=1&print_experiences=1",
    ] {
        let response = export_pdf_with_query(&fixture, resume_id, None, query);
        assert_eq!(
            response.status(),
            Status::BadRequest,
            "query {query} must be 400"
        );
    }

    let response = export_pdf_with_query(&fixture, missing_id, None, "?print_projects=0");
    assert_eq!(
        response.status(),
        Status::BadRequest,
        "invalid cap precedes access resolution even for absent resume"
    );

    assert!(
        !mock.invoked(),
        "renderer never invoked for invalid print caps"
    );
}

#[test]
fn renderer_exit70_maps_to_422_with_static_knob_naming_body() {
    let (_guard, _mock) = MockRenderer::install("exit70");
    let fixture = support::Fixture::new(9_226_054);
    let resume_id = create_resume(&fixture, "Overflow Resume", "public");

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::UnprocessableEntity);
    let body = response.into_string().expect("422 body");
    assert!(
        body.contains("print_projects"),
        "422 body names print_projects knob: {body}"
    );
    assert!(
        body.contains("print_experiences"),
        "422 body names print_experiences knob: {body}"
    );

    let second = export_pdf(&fixture, resume_id, None);
    assert_eq!(second.status(), Status::UnprocessableEntity);
    let second_body = second.into_string().expect("422 body");
    assert_eq!(body, second_body, "overflow body constant across renders");
}

#[test]
fn openapi_documents_pdf_export_binary_and_statuses() {
    let rocket = api::build_rocket(shared::node_config::NodeConfig { port: 53421 });
    let client = rocket::local::blocking::Client::tracked(rocket).expect("rocket client");
    let response = client.get("/api/openapi.json").dispatch();
    assert_eq!(response.status(), Status::Ok);
    let openapi: Value =
        serde_json::from_str(&response.into_string().expect("openapi body")).expect("openapi json");
    let operation = openapi["paths"]["/resume/{resume_id}/export/pdf"]["get"]
        .as_object()
        .expect("PDF export operation");
    let responses = operation["responses"].as_object().expect("responses");
    for status in ["200", "400", "422", "404", "503", "500"] {
        assert!(
            responses.contains_key(status),
            "missing documented status {}",
            status
        );
    }
    let parameters = operation["parameters"]
        .as_array()
        .expect("operation parameters");
    for cap in ["print_projects", "print_experiences"] {
        assert!(
            parameters
                .iter()
                .any(|param| param["name"] == cap && param["in"] == "query"),
            "missing documented query param {}",
            cap
        );
    }
    let pdf_content = responses["200"]["content"]["application/pdf"]
        .as_object()
        .expect("application/pdf content");
    assert_eq!(pdf_content["schema"]["type"], "string");
    assert_eq!(pdf_content["schema"]["format"], "binary");
}

#[test]
fn error_response_excludes_renderer_paths_and_resume_input_content() {
    let mut fixture = support::Fixture::new(9_226_014);
    let unique_content = "pdf-secret-resume-content-9171";
    let resume_id = create_resume(&fixture, unique_content, "public");
    fixture.track_resume_id(resume_id);
    let (_guard, mock) = MockRenderer::install("exit2");
    let renderer_fragment = mock
        .script
        .file_name()
        .and_then(OsStr::to_str)
        .expect("script name")
        .to_string();

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::InternalServerError);
    let body = response.into_string().expect("error body");
    assert!(!body.contains(&renderer_fragment));
    assert!(!body.contains(unique_content));
    assert!(!body.contains("CSS_RESUME_RENDERER_PATH"));
}

fn captured_profile_image(mock: &MockRenderer) -> Value {
    let capture = mock.capture_json();
    capture["inputJson"]["document"]["resume"]["profile_image_url"].clone()
}

#[test]
fn relative_profile_image_passes_through_verbatim() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_080);
    let resume_id = create_resume_with_image(
        &fixture,
        "Image Resume",
        "public",
        Value::String("img/profile.jpg".to_string()),
    );

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(
        captured_profile_image(&mock),
        Value::String("img/profile.jpg".to_string()),
        "renderer-relative values reach the renderer verbatim"
    );
}

#[test]
fn data_url_profile_image_passes_through_verbatim() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_081);
    let data = "data:image/png;base64,iVBOR".to_string();
    let resume_id = create_resume_with_image(
        &fixture,
        "Data Image Resume",
        "public",
        Value::String(data.clone()),
    );

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(captured_profile_image(&mock), Value::String(data));
}

#[test]
fn http_profile_image_is_nulled_without_fetch() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_082);
    let resume_id = create_resume_with_image(
        &fixture,
        "Http Image Resume",
        "public",
        Value::String("http://example.com/x.png".to_string()),
    );

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(
        captured_profile_image(&mock),
        Value::Null,
        "http: URLs never reach the renderer or the fetcher"
    );
}

#[test]
fn https_blocked_ip_literal_is_nulled_fast() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_083);
    for (index, url) in [
        "https://127.0.0.1/x.png",
        "https://169.254.169.254/latest/meta-data",
        "https://192.168.1.1/x.png",
        "https://[::1]/x.png",
        "https://[64:ff9b::7f00:1]/x.png",
    ]
    .iter()
    .enumerate()
    {
        let resume_id = create_resume_with_image(
            &fixture,
            &format!("Blocked Image {index}"),
            "public",
            Value::String(url.to_string()),
        );
        let response = export_pdf(&fixture, resume_id, None);
        assert_eq!(response.status(), Status::Ok, "{url}");
        assert_eq!(
            captured_profile_image(&mock),
            Value::Null,
            "blocked literal {url} must be nulled"
        );
    }
}

#[test]
fn non_web_scheme_profile_image_is_nulled() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_084);
    let resume_id = create_resume_with_image(
        &fixture,
        "Scheme Image Resume",
        "public",
        Value::String("javascript:alert(1)".to_string()),
    );

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(captured_profile_image(&mock), Value::Null);
}

#[test]
fn absent_profile_image_stays_null() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_085);
    let resume_id = create_resume(&fixture, "No Image Resume", "public");

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    assert_eq!(captured_profile_image(&mock), Value::Null);
}

#[test]
fn remote_project_image_url_passes_verbatim_without_fetch() {
    let (_guard, mock) = MockRenderer::install("success");
    let fixture = support::Fixture::new(9_226_086);
    let resume_id = create_resume(&fixture, "Project Image Resume", "public");
    let project_id = create_project(&fixture, resume_id, "Proj", Some(1));
    put_json(
        &fixture,
        format!("/api/portfolio_projects/{project_id}"),
        serde_json::json!({
            "resume_id": resume_id,
            "project_name": "Proj",
            "image_url": "https://attacker.example.com/beacon.png",
            "active": true
        }),
    );

    let response = export_pdf(&fixture, resume_id, None);
    assert_eq!(response.status(), Status::Ok);
    let capture = mock.capture_json();
    let projects = capture["inputJson"]["document"]["portfolio_projects"]
        .as_array()
        .expect("projects array");
    let urls: Vec<&str> = projects
        .iter()
        .filter_map(|p| p["image_url"].as_str())
        .collect();
    assert!(
        urls.contains(&"https://attacker.example.com/beacon.png"),
        "portfolio image urls pass verbatim for renderer-side policy; never fetched backend-side: {urls:?}"
    );
}
