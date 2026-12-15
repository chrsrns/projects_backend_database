# Rust Profile Management Backend

Rust backend server I wrote for managing some of my online profile data. I intend to use this to centralize my profile information across my other projects. This uses a CLEAN architecture to make extensibility easier.

## Workspace layout

This repository is a Rust Cargo workspace with the following crates:

- **api**: Rocket HTTP layer
- **application**: Business logic
- **domain**: Core models + Diesel schema mapping
- **infrastructure**: Database connection + migrations
- **shared**: Shared response models and cross-cutting utilities
- **api_playground**: Leptos WASM interactive API explorer

## API server

The API is served by Rocket.

The primary binary is `src/main.rs` (CLI) which launches the Rocket server via `api::build_rocket()`.

All HTTP routes are mounted under the `/api` prefix.

### API Documentation

The API is documented using OpenAPI 3.0 and served via Swagger UI.

- Swagger UI: **GET** `/api/docs/`
- OpenAPI JSON: **GET** `/api/openapi.json`
- API Playground (interactive explorer): **GET** `/api_playground/`

### WebSocket (realtime resume change notifications)

- **GET** `/api/ws`

Subscribe with `{"type":"subscribe","resume_id":"<uuid>","token":"<session uuid>"}`. The token is optional and only widens access: one that cannot be resolved (absent, expired, unknown, or malformed) is treated as no token at all, and the subscription is decided by the resume's visibility — a `public` or `unlisted` resume subscribes, a `private` one answers `{"type":"error","message":"forbidden"}`. A denied re-subscribe leaves the subscription already live on that connection untouched.

### Response format

Handlers wrap results using `shared::response_models::Response<T>` and serialize the wrapper to JSON.

### Authentication

A session token is an opaque UUID recorded in `sessions` with a 24-hour expiry, sent as `Authorization: Bearer <token>` (a lowercase `bearer` prefix is accepted too).

The read routes that are open to anonymous callers — `GET /api/resumes`, `GET /api/resume/{id}`, the section lists, `GET /api/resume/{id}/variants`, and the Markdown export — treat a bearer they cannot resolve (expired, unknown, or malformed) as absent and answer with the anonymous response. A stale token left in the browser therefore renders public content rather than an error. `GET /api/auth/me`, the write routes, and the Markdown import routes stay strict and answer `401` for any bearer they cannot resolve. A session lookup that fails outright answers `5xx`, never `401`, so a transient database problem cannot make a client discard a session that is still valid.

#### API tokens

A login session expires after 24 hours, which is unusable for an unattended agent. Mint a long-lived API token once and paste it into the agent's settings; it authenticates exactly like a session and resolves through the same bearer path.

```bash
# HTTP (any authenticated client)
curl -X POST http://localhost:8000/api/auth/tokens \
  -H "Authorization: Bearer <session>" -H "Content-Type: application/json" \
  -d '{"label": "JobPilot agent"}'
# → 201 {"body": {"id": "...", "token": "<uuid>", "label": "JobPilot agent", "created_at": "...", "expires_at": "..."}}

# CLI (no server needed; talks to DATABASE_URL directly)
cargo run -- token mint --email you@example.com --label "JobPilot agent"
cargo run -- token list --email you@example.com
cargo run -- token revoke --email you@example.com --id <token-id>
```

- The plaintext is shown **once**, in the mint response or the `token mint` output. Only its SHA-256 digest is stored, so it cannot be recovered later; mint a new one if it is lost.
- Expiry is fixed at **365 days** from mint. Re-mint before then and revoke the old token.
- `GET /api/auth/tokens` lists metadata only (no plaintext), newest first, including revoked and expired rows.
- `DELETE /api/auth/tokens/{id}` revokes; repeat revokes are no-ops. Revocation takes effect on the next request; an already-open WebSocket subscription keeps receiving events until it disconnects.
- `POST /api/auth/logout` terminates only the credential that called it: a session logout never kills an agent token, and logging out with a token revokes that token.
- A token carries the same authority as a login session, including minting sibling tokens. There is no "revoke all" — list and revoke each token individually if a credential leaks.

### Resume endpoints

Resume bodies are returned as a flat, viewer-aware payload: every stored resume column plus `is_variant`, `base_resume_id`, `show_variant_tag` and the variant targeting fields. Whether a variant advertises itself depends on whether the caller may read its base resume, and `show_variant_tag` is only returned to the owner.

- **GET** `/api/resumes` — public resumes plus the caller's own private ones, as a grouped page `{items, total, limit, offset}`. Each item is a `ResumeGroup` `{base, variants[]}`: a variant whose base the caller can read nests under its base and never counts as its own row. Supports `limit`/`offset` (max 100, default 20), `sort` (`id`/`name`/`updated_at`), `order` (`asc`/`desc`), and whitespace-AND `search` that qualifies a group on the base row or any caller-visible variant
- **GET** `/api/resume/{id}` — a single resume
- **POST** `/api/new_resume` — create a base resume (Bearer auth)
- **PUT** `/api/resume/{id}` — update a resume; variant targeting fields are only accepted on variants (Bearer auth)
- **DELETE** `/api/resume/{id}` — delete a resume, `409` while variants still exist (Bearer auth)

### Targeted variants

A variant is a full deep copy of a base resume, tagged with the company, role, target date and job description it was tailored for. A variant is an ordinary resume: it owns its content and its children, it is edited and deleted on its own, and it is never nested inside another variant.

- **POST** `/api/resume/{id}/variants` — clone a base resume into a variant (Bearer auth, owner only)
- **GET** `/api/resume/{id}/variants` — list a base resume's variants, newest target first, undated last

Variant targeting metadata round-trips through a `---` front-matter block in the Markdown export/import (see the format document); it stays out of `ResumeDocument`.

### Revision history

Every edit that changes stored state records a revision: the whole resume, children included, exactly as it stood *before* that edit. Revision 1 therefore holds the state that preceded the first edit, and the current resume is the live row rather than a revision. Creating a resume records nothing, because there is no before-image to keep.

History is owner-only, including for a public or unlisted resume: a revision can hold content the current visibility hides, so holding the link is not enough. The trail is kept in full with no pruning, and it cascades away when the resume is deleted.

- **GET** `/api/resume/{id}/revisions` — the timeline, newest first, without snapshot bodies (Bearer auth, owner only)
- **GET** `/api/resume/{id}/revisions/{n}` — one revision with the state it recorded (Bearer auth, owner only)
- **GET** `/api/resume/{id}/revisions/{n}/diff` — what the edit changed, as JSON Pointers; add `?unified=true` for a unified text diff (Bearer auth, owner only)
- **POST** `/api/resume/{id}/revisions/{n}/restore` — put the state before edit `n` back (Bearer auth, owner only)

A restore body carries the revision the client believes is current (`{"expected_revision": 3}`); a stale value answers `409` and writes nothing. A successful restore appends the state it replaced as a new revision, so the trail stays complete and the head is always the newest entry. It rewrites content only: row identity, author and base linkage are untouched, a variant keeps its email, and restoring an address another base resume has since claimed is refused with `409`.

Children are reinserted on restore, so child ids change while content, `display_order` and `active` survive. Diff paths address children by position rather than by id for that reason, and a renumbering with identical content is not reported as a change.

### Markdown resume endpoints

Markdown bodies are accepted as `text/markdown` up to 1 MiB (larger payloads get a `413`). Every export opens with a front-matter block whose `resume_id` marker routes a re-import back onto that row; `POST /api/resume/import/markdown` resolves marker, then email match, then create. Stripping the marker imports the content as a new resume. The explicit route `POST /api/resume/{id}/import/markdown` targets the URL id (owner only; a disagreeing marker answers `400`). On a variant target the `Email`/`Visibility` bullets are validated but ignored, and the front-matter metadata keys apply with absent = no change and empty/`null` = `NULL`.

- **GET** `/api/resume/{id}/export/markdown` — export a resume as Markdown (public resumes are anonymous, private need owner auth)
- **POST** `/api/resume/import/markdown` — import Markdown into a resume (Bearer auth)
- **POST** `/api/resume/{id}/import/markdown` — import Markdown into the named resume or variant (Bearer auth, owner)
- **GET** `/api/resume/markdown-format` — the Markdown format specification (anonymous)
- **POST** `/api/resume/validate/markdown` — validate Markdown against the parser (anonymous, no database access). Always `200` with `Response<MarkdownValidationReport>`: `{body: {valid, errors: [{section, message}]}}` (`section` may be `null`).
- **POST** `/api/resume/convert/markdown` — convert Markdown to a resume document (anonymous, no database access). `200` with `Response<ResumeDocumentEnvelope>`: `{body: {schema_version, generator, document}}`; `400` on invalid Markdown.
- **GET** `/api/resume/document-schema` — OpenAPI 3.0 components fragment for `ResumeDocument` (anonymous), used by external consumers such as renderers.

The resume document contract lives in `shared::resume_document`. `schema_version` is `2`; it is bumped only on breaking shape changes.

### PDF resume endpoint

- **GET** `/api/resume/{id}/export/pdf` — export a resume as a PDF attachment. Public and unlisted resumes are anonymous; private resumes need owner auth. The route is read-only: it creates no revision, publishes no realtime event, and writes no resume state. Optional query params `print_projects` and `print_experiences` (positive integers) cap portfolio projects and work experiences in print output, matching the css-resume print-cap query parameters; invalid values answer `400`. When the resume content exceeds one print page the renderer refuses to clip it and the route answers `422` — retry with tighter print caps.

PDF rendering is delegated to the `css-resume` renderer so the download uses that project's normal print layout rather than a second backend template. Configure `CSS_RESUME_RENDERER_PATH` with the path to `scripts/render-pdf.js` in a schema-v2-capable `css-resume` checkout. Relative paths resolve against the backend process working directory. A missing or invalid path is detected when a PDF request arrives and answers `503`; it does not prevent the API from starting.

The renderer host needs Node.js and the pinned Playwright Chromium revision:

```bash
cd /path/to/css-resume
npm install
npx playwright-core install chromium
```

The backend invokes `node <CSS_RESUME_RENDERER_PATH> --json <input.json> --out <output.pdf>` once per accepted render, appending `--print-projects N` / `--print-experiences N` only when the caller passed the corresponding cap. Renderer `exit 69` means the renderer runtime or browser is unavailable and maps to `503`; renderer `exit 70` means print layout overflow and maps to `422`; other render failures map to `500`. The post-spawn render timeout is 60 seconds. One render is in flight at a time with at most 4 waiting requests; a request arriving when those waiting slots are full receives an immediate `503`. Profile image fetching adds at most 40 seconds per render (4 redirect-chain requests with a 10 second per-hop budget), so worst-case latency for an accepted request is about 500 seconds.

Renderer input is written to a fresh private temporary directory for each invocation. Renderer stdout and stderr are discarded, child-process environment variables are limited to an explicit allowlist, and no auth tokens, database credentials, or API secrets are supplied to the renderer or browser. The renderer network contract allows only its local origin and `data:` URLs. Output is accepted only when it begins with `%PDF-` and is at most 32 MiB.

The profile image is the one exception to remote-image omission, handled server-side rather than by the browser. A stored `profile_image_url` is classified on its trimmed form: absolute `https:` URLs are fetched by the backend and embedded as `data:` URLs in the renderer input; `data:` URLs and renderer-relative paths (for example `img/profile.jpg`, resolved against the renderer local origin) pass through verbatim; anything else — `http:`, other schemes, protocol-relative or backslash-leading values — is dropped from the PDF input silently. The server-side fetch is hardened against SSRF: port 443 only, no userinfo, at most 3 redirects with every hop revalidated, DNS answers pinned for the connection and fail-closed when any candidate is a loopback, private, link-local, CGNAT, multicast, or other special-use address — including IPv4 embedded in IPv6-mapped, IPv4-compatible, NAT64, or 6to4 forms. Responses must be 2xx JPEG, PNG, or WebP with magic bytes matching the declared type, streamed with a 2 MiB cap and a 10 second per-hop budget. Every render re-fetches; nothing is cached. Any failure — DNS, connect, TLS, validation, content — silently omits the image and the PDF still renders. The fetch runs inside the render concurrency permit, so at most one image fetch is in flight and egress bandwidth stays bounded. Operators should note this means anonymous viewers of a public resume trigger backend egress to the image host chosen by the resume owner.

A conditional smoke test is available when the renderer checkout and pinned Chromium are installed:

```bash
CSS_RESUME_RENDERER_PATH=/path/to/css-resume/scripts/render-pdf.js \
  python3 scripts/pdf_renderer_smoke.py
```

The smoke test exits successfully with an explicit skip message when the renderer or browser runtime is unavailable.

## Development

### Prerequisites

- Rust (edition 2024 compatible toolchain)
- PostgreSQL
- A `DATABASE_URL` environment variable (typically provided via a local `.env`)

### Database

- Migrations live under `infrastructure/migrations` (Diesel-style migration folders).

### Run the API

From the repository root:

```bash
cargo run -- serve
```

### Cross-Compilation

#### Cargo configuration

- `.cargo/config.toml` contains the Cargo settings that does not affect host compilation.
- `.cargo/config.aarch64.toml` contains additional environment configuration used only when cross-compiling for `aarch64-unknown-linux-gnu`.
    - Keeping the `aarch64` cross-compilation settings in a separate TOML file avoids interfering with native `cargo run` on x86-64 while still allowing cross-target builds when explicitly requested.

#### Host machine setup

On my Fedora machine, I needed to install the following packages to cross-compile for `aarch64-unknown-linux-gnu`:

```bash
sudo dnf install sysroot-aarch64-fc42-glibc.noarch

sudo dnf --installroot=/usr/aarch64-redhat-linux/sys-root/fc42 \
         --releasever=42 \
         --forcearch=aarch64 \
         --use-host-config \
         install sqlite-devel libgcc glibc-devel gcc libpq-devel

# BUG: Create development symlink for libgcc_s.so since it's missing in fedora:42
cd /usr/aarch64-redhat-linux/sys-root/fc42/usr/lib64
sudo ln -sf libgcc_s.so.1 libgcc_s.so
cd -
```

#### Using Docker for Cross-Compilation

A `Containerfile` is written to make it easier to cross-compile. To cross-compile a binary for aarch64 and on Domcloud's platform, run:

```bash
docker buildx build \
  --platform linux/arm64 \
  --target artifact \
  --output type=local,dest=./docker-build-out \
  -f Containerfile \
  .
```

## TODO

- [x] Setup basic project structure and architecture
- [x] Setup database schema and migrations
- [x] Setup database connection and Diesel integration
- [x] Setup API routes and basic handlers
- [x] Add tests to the `api` modules
- [x] Add a root-level binary purpose (CLI `serve` launches Rocket)
- [x] Add authentication handlers for `users` and `sessions` (schema/migrations already exist)
- [x] Add request/response examples for each endpoint (curl + JSON payloads)
- [ ] Add automated integration tests for full CRUD via HTTP
- [ ] Improve error handling: avoid `unwrap()` in handlers and standardize error payloads
