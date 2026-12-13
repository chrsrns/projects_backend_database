use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// Public render timeout. The clock starts after the Node process has
/// spawned successfully.
pub const PDF_RENDER_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_PDF_OUTPUT_BYTES: u64 = 32 * 1024 * 1024;

/// Caller-controlled print caps forwarded to the renderer CLI. Absent caps
/// omit their flag so renderer defaults apply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PdfPrintCaps {
    pub projects: Option<u32>,
    pub experiences: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfRendererError {
    PrintOverflow,
    RendererConfigUnavailable,
    RendererUnavailable,
    NodeUnavailable,
    SpawnFailed,
    WaitFailed,
    Timeout,
    NonzeroExit,
    MissingOutput,
    InvalidOutput,
    OversizeOutput,
    UnreadableOutput,
    TempDirFailed,
    CleanupFailed,
}

impl PdfRendererError {
    pub fn is_service_unavailable(self) -> bool {
        matches!(
            self,
            PdfRendererError::RendererConfigUnavailable
                | PdfRendererError::RendererUnavailable
                | PdfRendererError::NodeUnavailable
        )
    }

    pub fn message(self) -> &'static str {
        match self {
            PdfRendererError::PrintOverflow => "PDF renderer print layout overflow",
            PdfRendererError::RendererConfigUnavailable => "PDF renderer configuration unavailable",
            PdfRendererError::RendererUnavailable => "PDF renderer unavailable",
            PdfRendererError::NodeUnavailable => "PDF renderer runtime unavailable",
            PdfRendererError::SpawnFailed => "PDF renderer spawn failed",
            PdfRendererError::WaitFailed => "PDF renderer wait failed",
            PdfRendererError::Timeout => "PDF renderer timed out",
            PdfRendererError::NonzeroExit => "PDF renderer failed",
            PdfRendererError::MissingOutput => "PDF renderer output missing",
            PdfRendererError::InvalidOutput => "PDF renderer output invalid",
            PdfRendererError::OversizeOutput => "PDF renderer output too large",
            PdfRendererError::UnreadableOutput => "PDF renderer output unreadable",
            PdfRendererError::TempDirFailed => "PDF renderer temporary storage failed",
            PdfRendererError::CleanupFailed => "PDF renderer cleanup failed",
        }
    }
}

/// Validates the configured renderer script without exposing its path in
/// errors. Relative paths intentionally resolve against the backend process
/// current working directory, matching normal process invocation semantics.
pub fn validate_renderer_config(renderer_path: &Path) -> Result<(), PdfRendererError> {
    if renderer_path.as_os_str().is_empty() {
        return Err(PdfRendererError::RendererConfigUnavailable);
    }
    let metadata = std::fs::metadata(renderer_path)
        .map_err(|_| PdfRendererError::RendererConfigUnavailable)?;
    if !metadata.is_file() {
        return Err(PdfRendererError::RendererConfigUnavailable);
    }
    std::fs::File::open(renderer_path).map_err(|_| PdfRendererError::RendererConfigUnavailable)?;
    Ok(())
}

/// Renders one input document through the configured Node renderer.
pub fn render_pdf(
    renderer_path: &Path,
    input_json: &[u8],
    print_caps: &PdfPrintCaps,
) -> Result<Vec<u8>, PdfRendererError> {
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    render_pdf_with_timeout_env(
        renderer_path,
        input_json,
        print_caps,
        PDF_RENDER_TIMEOUT,
        &env,
    )
}

fn render_pdf_with_timeout_env(
    renderer_path: &Path,
    input_json: &[u8],
    print_caps: &PdfPrintCaps,
    timeout: Duration,
    env: &[(OsString, OsString)],
) -> Result<Vec<u8>, PdfRendererError> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    validate_renderer_config(renderer_path)?;

    let tempdir = tempfile::Builder::new()
        .prefix("resume-pdf-")
        .tempdir()
        .map_err(|_| PdfRendererError::TempDirFailed)?;

    let result = (|| {
        std::fs::set_permissions(tempdir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|_| PdfRendererError::TempDirFailed)?;

        let input_path = tempdir.path().join("input.json");
        let output_path = tempdir.path().join("output.pdf");
        let mut input_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&input_path)
            .map_err(|_| PdfRendererError::TempDirFailed)?;
        input_file
            .write_all(input_json)
            .map_err(|_| PdfRendererError::TempDirFailed)?;
        drop(input_file);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&output_path)
            .map_err(|_| PdfRendererError::TempDirFailed)?;

        let mut command = Command::new("node");
        command
            .arg(renderer_path)
            .arg("--json")
            .arg(&input_path)
            .arg("--out")
            .arg(&output_path);
        if let Some(projects) = print_caps.projects {
            command.arg("--print-projects").arg(projects.to_string());
        }
        if let Some(experiences) = print_caps.experiences {
            command
                .arg("--print-experiences")
                .arg(experiences.to_string());
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_clear();
        for key in ALLOWED_ENV_KEYS {
            if let Some(value) = env_value(env, key) {
                command.env(key, value);
            }
        }
        command.process_group(0);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(PdfRendererError::NodeUnavailable);
            }
            Err(_) => return Err(PdfRendererError::SpawnFailed),
        };

        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() >= timeout => {
                    kill_process_group(&mut child);
                    return Err(PdfRendererError::Timeout);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    kill_process_group(&mut child);
                    return Err(PdfRendererError::WaitFailed);
                }
            }
        };

        if status.code() == Some(69) {
            return Err(PdfRendererError::RendererUnavailable);
        }
        if status.code() == Some(70) {
            return Err(PdfRendererError::PrintOverflow);
        }
        if !status.success() {
            return Err(PdfRendererError::NonzeroExit);
        }

        let metadata = match std::fs::metadata(&output_path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(PdfRendererError::MissingOutput);
            }
            Err(_) => return Err(PdfRendererError::UnreadableOutput),
        };
        if !metadata.is_file() {
            return Err(PdfRendererError::UnreadableOutput);
        }
        if metadata.len() > MAX_PDF_OUTPUT_BYTES {
            return Err(PdfRendererError::OversizeOutput);
        }
        std::fs::set_permissions(&output_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| PdfRendererError::UnreadableOutput)?;
        let output = std::fs::read(&output_path).map_err(|_| PdfRendererError::UnreadableOutput)?;
        if !output.starts_with(b"%PDF-") {
            return Err(PdfRendererError::InvalidOutput);
        }
        Ok(output)
    })();

    finish_cleanup(tempdir, result)
}

const ALLOWED_ENV_KEYS: [&str; 6] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "PLAYWRIGHT_BROWSERS_PATH",
];

fn env_value<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsString> {
    env.iter()
        .find(|(candidate, _)| candidate.as_os_str() == std::ffi::OsStr::new(key))
        .map(|(_, value)| value)
}

fn kill_process_group(child: &mut std::process::Child) {
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.wait();
}

fn finish_cleanup(
    tempdir: tempfile::TempDir,
    result: Result<Vec<u8>, PdfRendererError>,
) -> Result<Vec<u8>, PdfRendererError> {
    match result {
        Ok(output) => tempdir
            .close()
            .map(|_| output)
            .map_err(|_| PdfRendererError::CleanupFailed),
        Err(err) => {
            drop(tempdir);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::path::PathBuf;

    fn js_path(path: &Path) -> String {
        let value = path
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!("\"{}\"", value)
    }

    struct RendererFixture {
        _dir: tempfile::TempDir,
        script: PathBuf,
        capture: PathBuf,
        meta: PathBuf,
        argv: PathBuf,
        pid_file: PathBuf,
        _counter: PathBuf,
    }

    impl RendererFixture {
        fn new(mode: &str) -> Self {
            let dir = tempfile::tempdir().expect("fixture tempdir");
            let script = dir.path().join("renderer.js");
            let capture = dir.path().join("capture.jsonl");
            let meta = dir.path().join("meta.txt");
            let argv = dir.path().join("argv.txt");
            let pid_file = dir.path().join("grandchild.pid");
            let counter = dir.path().join("counter.txt");
            let script_body = format!(
                r#"
const fs = require('fs');
const path = require('path');
const childProcess = require('child_process');
const mode = {mode};
const capturePath = {capture};
const metaPath = {meta};
const argvPath = {argv};
const pidPath = {pid_file};
const counterPath = {counter};
const argv = process.argv.slice(2);
const inputPath = argv[argv.indexOf('--json') + 1];
const outputPath = argv[argv.indexOf('--out') + 1];
function modeOf(file) {{
  try {{ return (fs.statSync(file).mode & 0o777).toString(8); }} catch (_) {{ return null; }}
}}
let count = 0;
try {{ count = Number(fs.readFileSync(counterPath, 'utf8')); }} catch (_) {{}}
fs.writeFileSync(counterPath, String(count + 1));
fs.writeFileSync(argvPath, argv.join('\n') + '\n', {{ flag: 'a' }});
fs.writeFileSync(metaPath, [
  `inputMode=${{modeOf(inputPath)}}`,
  `outputModeBefore=${{modeOf(outputPath)}}`,
  `tempDirMode=${{modeOf(path.dirname(inputPath))}}`,
  `tempDir=${{path.dirname(inputPath)}}`
].join('\n') + '\n', {{ flag: 'a' }});
const capture = {{
  env: {{
    PATH: process.env.PATH ?? null,
    HOME: process.env.HOME ?? null,
    DATABASE_URL: process.env.DATABASE_URL ?? null,
    PDF_TEST_SECRET: process.env.PDF_TEST_SECRET ?? null,
    keys: Object.keys(process.env).sort()
  }}
}};
fs.writeFileSync(capturePath, JSON.stringify(capture) + '\n', {{ flag: 'a' }});
if (mode === 'hang-grandchild') {{
  const child = childProcess.spawn(process.execPath, ['-e', 'setInterval(() => {{}}, 1000)'], {{ stdio: 'ignore' }});
  fs.writeFileSync(pidPath, String(child.pid));
  setInterval(() => {{}}, 1000);
}} else if (mode === 'hang') {{
  setInterval(() => {{}}, 1000);
}} else if (mode === 'exit69') {{
  process.exit(69);
}} else if (mode === 'exit2') {{
  process.exit(2);
}} else if (mode === 'missing-output') {{
  fs.unlinkSync(outputPath);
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
}} else if (mode === 'flaky-success') {{
  if (count === 0) {{
    fs.writeFileSync(outputPath, '%PDF-first');
    process.exit(0);
  }}
  process.exit(0);
}} else {{
  if (mode === 'noisy-success') {{
    const noise = 'x'.repeat(2 * 1024 * 1024);
    process.stdout.write(noise);
    process.stderr.write(noise);
  }}
  fs.writeFileSync(outputPath, '%PDF-unit');
  process.exit(0);
}}
"#,
                mode = serde_json_string(mode),
                capture = js_path(&capture),
                meta = js_path(&meta),
                argv = js_path(&argv),
                pid_file = js_path(&pid_file),
                counter = js_path(&counter),
            );
            fs::write(&script, script_body).expect("write renderer fixture");
            RendererFixture {
                _dir: dir,
                script,
                capture,
                meta,
                argv,
                pid_file,
                _counter: counter,
            }
        }

        fn render(&self, timeout: Duration) -> Result<Vec<u8>, PdfRendererError> {
            render_pdf_with_timeout_env(
                &self.script,
                b"{\"test\":true}",
                &PdfPrintCaps::default(),
                timeout,
                &test_env(),
            )
        }

        fn render_with_env(
            &self,
            timeout: Duration,
            env: &[(OsString, OsString)],
        ) -> Result<Vec<u8>, PdfRendererError> {
            render_pdf_with_timeout_env(
                &self.script,
                b"{\"test\":true}",
                &PdfPrintCaps::default(),
                timeout,
                env,
            )
        }

        fn meta_value(&self, key: &str) -> String {
            fs::read_to_string(&self.meta)
                .expect("meta capture")
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{}=", key)))
                .expect("meta value")
                .to_string()
        }
    }

    fn serde_json_string(value: &str) -> String {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }

    fn test_env() -> Vec<(OsString, OsString)> {
        vec![
            (
                OsString::from("PATH"),
                std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin")),
            ),
            (OsString::from("HOME"), OsString::from("/tmp")),
        ]
    }

    fn secret_env() -> Vec<(OsString, OsString)> {
        let mut env = test_env();
        env.push((
            OsString::from("DATABASE_URL"),
            OsString::from("postgres-secret"),
        ));
        env.push((
            OsString::from("PDF_TEST_SECRET"),
            OsString::from("secret-value"),
        ));
        env
    }

    fn empty_path_env(dir: &Path) -> Vec<(OsString, OsString)> {
        vec![
            (OsString::from("PATH"), OsString::from(dir.as_os_str())),
            (OsString::from("HOME"), OsString::from("/tmp")),
        ]
    }

    fn assert_static_pathless(err: PdfRendererError, forbidden: &str) {
        let message = err.message();
        assert!(!message.contains(forbidden));
        assert!(!message.contains('/'));
    }

    #[test]
    fn renderer_invokes_node_cli_once_with_exact_args_and_discards_stdio() {
        let fixture = RendererFixture::new("noisy-success");

        let output = fixture
            .render(Duration::from_secs(5))
            .expect("render output");

        assert!(output.starts_with(b"%PDF-"));
        let argv = fs::read_to_string(&fixture.argv).expect("argv capture");
        let args: Vec<&str> = argv.lines().collect();
        assert_eq!(args.len(), 4);
        assert_eq!(args[0], "--json");
        assert!(args[1].ends_with("/input.json"));
        assert_eq!(args[2], "--out");
        assert!(args[3].ends_with("/output.pdf"));
        assert_eq!(
            fs::read_to_string(&fixture.capture)
                .expect("capture")
                .lines()
                .count(),
            1,
            "renderer invoked once"
        );
    }

    #[test]
    fn renderer_environment_is_allowlisted() {
        let fixture = RendererFixture::new("success");

        fixture
            .render_with_env(Duration::from_secs(5), &secret_env())
            .expect("render output");

        let capture = fs::read_to_string(&fixture.capture).expect("capture");
        assert!(capture.contains("\"DATABASE_URL\":null"));
        assert!(capture.contains("\"PDF_TEST_SECRET\":null"));
        assert!(capture.contains("\"keys\":[\"HOME\",\"PATH\"]"));
    }

    #[test]
    fn renderer_uses_private_tempdir_files_and_cleans_up() {
        let fixture = RendererFixture::new("success");

        fixture
            .render(Duration::from_secs(5))
            .expect("render output");

        assert_eq!(fixture.meta_value("inputMode"), "600");
        assert_eq!(fixture.meta_value("outputModeBefore"), "600");
        assert_eq!(fixture.meta_value("tempDirMode"), "700");
        let temp_dir = fixture.meta_value("tempDir");
        assert!(!Path::new(&temp_dir).exists(), "tempdir cleaned");
    }

    #[test]
    fn renderer_timeout_kills_process_group() {
        let fixture = RendererFixture::new("hang-grandchild");

        let err = fixture
            .render(Duration::from_millis(500))
            .expect_err("timeout error");

        assert_eq!(err, PdfRendererError::Timeout);
        let pid_text = fs::read_to_string(&fixture.pid_file).expect("grandchild pid");
        let pid: libc::pid_t = pid_text.trim().parse().expect("pid");
        for attempt in 0..20 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            assert!(
                attempt < 19,
                "grandchild process survived process-group kill"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn renderer_timeout_constant_is_60_seconds() {
        assert_eq!(PDF_RENDER_TIMEOUT, Duration::from_secs(60));
    }

    #[test]
    fn renderer_maps_exit69_node_missing_and_invalid_config() {
        let fixture = RendererFixture::new("exit69");
        assert_eq!(
            fixture.render(Duration::from_secs(5)),
            Err(PdfRendererError::RendererUnavailable)
        );

        let empty = tempfile::tempdir().expect("empty path dir");
        assert_eq!(
            fixture.render_with_env(Duration::from_secs(5), &empty_path_env(empty.path())),
            Err(PdfRendererError::NodeUnavailable)
        );

        let missing = empty.path().join("missing-renderer.js");
        assert_eq!(
            validate_renderer_config(&missing),
            Err(PdfRendererError::RendererConfigUnavailable)
        );
        assert_eq!(
            validate_renderer_config(empty.path()),
            Err(PdfRendererError::RendererConfigUnavailable)
        );
    }

    #[test]
    fn renderer_rejects_missing_invalid_oversize_and_unreadable_output() {
        for (mode, expected) in [
            ("missing-output", PdfRendererError::MissingOutput),
            ("invalid-output", PdfRendererError::InvalidOutput),
            ("oversize-output", PdfRendererError::OversizeOutput),
            ("directory-output", PdfRendererError::UnreadableOutput),
        ] {
            let fixture = RendererFixture::new(mode);
            assert_eq!(
                fixture.render(Duration::from_secs(5)),
                Err(expected),
                "{}",
                mode
            );
        }
    }

    #[test]
    fn renderer_does_not_reuse_stale_output() {
        let fixture = RendererFixture::new("flaky-success");

        assert!(
            fixture
                .render(Duration::from_secs(5))
                .expect("first render")
                .starts_with(b"%PDF-")
        );
        assert_eq!(
            fixture.render(Duration::from_secs(5)),
            Err(PdfRendererError::InvalidOutput),
            "second invocation must see a fresh empty output rather than stale bytes"
        );
    }

    #[test]
    fn renderer_relative_config_path_resolves_against_process_cwd() {
        let fixture = RendererFixture::new("success");
        let absolute = fixture.script.canonicalize().expect("canonical script");
        let cwd = std::env::current_dir().expect("cwd");
        let relative = relative_path(&cwd, &absolute);

        let output = render_pdf_with_timeout_env(
            &relative,
            b"{}",
            &PdfPrintCaps::default(),
            Duration::from_secs(5),
            &test_env(),
        )
        .expect("relative renderer path");

        assert!(output.starts_with(b"%PDF-"));
    }

    fn relative_path(base: &Path, target: &Path) -> PathBuf {
        use std::path::Component;
        let base: Vec<_> = base.components().collect();
        let target: Vec<_> = target.components().collect();
        let common = base
            .iter()
            .zip(target.iter())
            .take_while(|(left, right)| left == right)
            .count();
        let mut relative = PathBuf::new();
        for _ in common..base.len() {
            relative.push("..");
        }
        for component in &target[common..] {
            match component {
                Component::Normal(part) => relative.push(part),
                Component::RootDir => {}
                other => relative.push(other.as_os_str()),
            }
        }
        relative
    }

    #[test]
    fn renderer_error_messages_are_static_and_pathless() {
        let forbidden = "secret-renderer-path-9191";
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join(forbidden);
        let err = validate_renderer_config(&missing).expect_err("missing config");
        assert_static_pathless(err, forbidden);

        let fixture = RendererFixture::new("exit2");
        let err = fixture
            .render(Duration::from_secs(5))
            .expect_err("renderer failure");
        assert_static_pathless(err, fixture.script.to_str().expect("script path"));
    }

    #[test]
    fn test_env_helper_uses_os_strings() {
        assert!(test_env().iter().all(|(key, _)| OsStr::len(key) > 0));
    }
}
