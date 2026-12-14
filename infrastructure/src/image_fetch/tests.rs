//! Contract tests for the image fetch gauntlet (T194 red suite).
//! Validation matrices are pure; hop mechanics run against a loopback TLS
//! listener through the injected seams (V288) — TLS verification stays on.

use super::*;
use std::net::{Ipv4Addr, Ipv6Addr};

// ---------- classification matrix (V287/V291) ----------

#[test]
fn classifies_absolute_https_as_fetch() {
    match classify_profile_image_url("https://example.com/img.jpg") {
        ImageDisposition::Fetch(u) => assert_eq!(u.host_str(), Some("example.com")),
        other => panic!("expected Fetch, got {other:?}"),
    }
}

#[test]
fn classifies_trimming_and_case_insensitive_scheme() {
    assert!(matches!(
        classify_profile_image_url("  https://example.com/x.png  "),
        ImageDisposition::Fetch(_)
    ));
    assert!(matches!(
        classify_profile_image_url("HTTPS://example.com/x.png"),
        ImageDisposition::Fetch(_)
    ));
}

#[test]
fn classifies_http_and_other_schemes_as_null() {
    assert_eq!(
        classify_profile_image_url("http://example.com/x.png"),
        ImageDisposition::Null
    );
    assert_eq!(
        classify_profile_image_url("javascript:alert(1)"),
        ImageDisposition::Null
    );
    assert_eq!(
        classify_profile_image_url("file:///etc/passwd"),
        ImageDisposition::Null
    );
}

#[test]
fn classifies_data_url_as_pass_through() {
    assert_eq!(
        classify_profile_image_url("data:image/png;base64,iVBOR"),
        ImageDisposition::PassThrough
    );
}

#[test]
fn classifies_relative_paths_as_pass_through() {
    assert_eq!(
        classify_profile_image_url("img/profile.jpg"),
        ImageDisposition::PassThrough
    );
    assert_eq!(
        classify_profile_image_url("/img/profile.jpg"),
        ImageDisposition::PassThrough
    );
}

#[test]
fn classifies_protocol_relative_and_backslash_leaders_as_null() {
    assert_eq!(
        classify_profile_image_url("//evil.com/x.png"),
        ImageDisposition::Null
    );
    assert_eq!(
        classify_profile_image_url("\\\\evil.com/x.png"),
        ImageDisposition::Null
    );
}

#[test]
fn classifies_empty_as_null() {
    assert_eq!(classify_profile_image_url(""), ImageDisposition::Null);
    assert_eq!(classify_profile_image_url("   "), ImageDisposition::Null);
}

// ---------- IP admission matrix (V278) ----------

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

#[test]
fn admits_public_ipv4() {
    assert!(ip_admitted(v4(8, 8, 8, 8)));
    assert!(ip_admitted(v4(1, 1, 1, 1)));
    assert!(ip_admitted(v4(140, 82, 121, 4)));
}

#[test]
fn blocks_special_ipv4_ranges() {
    for ip in [
        v4(0, 0, 0, 0),
        v4(0, 1, 2, 3),
        v4(10, 0, 0, 1),
        v4(100, 64, 0, 1),
        v4(100, 127, 255, 254),
        v4(127, 0, 0, 1),
        v4(169, 254, 169, 254),
        v4(172, 16, 0, 1),
        v4(172, 31, 255, 254),
        v4(192, 0, 0, 8),
        v4(192, 0, 2, 1),
        v4(192, 168, 0, 1),
        v4(198, 18, 0, 1),
        v4(198, 19, 255, 254),
        v4(198, 51, 100, 1),
        v4(203, 0, 113, 1),
        v4(224, 0, 0, 1),
        v4(240, 0, 0, 1),
        v4(255, 255, 255, 255),
    ] {
        assert!(!ip_admitted(ip), "{ip} must be blocked");
    }
}

#[test]
fn blocks_boundary_adjacent_behavior() {
    assert!(ip_admitted(v4(11, 0, 0, 1)));
    assert!(ip_admitted(v4(172, 15, 0, 1)));
    assert!(ip_admitted(v4(172, 32, 0, 1)));
    assert!(ip_admitted(v4(100, 63, 255, 255)));
    assert!(ip_admitted(v4(100, 128, 0, 0)));
}

fn v6(s: [u16; 8]) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ))
}

#[test]
fn blocks_ipv6_loopback_unspecified_multicast() {
    assert!(!ip_admitted("::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("::".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("ff02::1".parse::<IpAddr>().unwrap()));
}

#[test]
fn blocks_ipv6_ula_linklocal_sitelocal() {
    assert!(!ip_admitted("fd00::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("fc00::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("fe80::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("fec0::1".parse::<IpAddr>().unwrap()));
}

#[test]
fn decodes_and_revalidates_ipv4_mapped() {
    // ::ffff:127.0.0.1 blocked; ::ffff:8.8.8.8 admitted
    assert!(!ip_admitted("::ffff:127.0.0.1".parse::<IpAddr>().unwrap()));
    assert!(ip_admitted("::ffff:8.8.8.8".parse::<IpAddr>().unwrap()));
}

#[test]
fn decodes_and_revalidates_ipv4_compatible() {
    // ::127.0.0.1 blocked; ::8.8.8.8 admitted
    assert!(!ip_admitted(v6([0, 0, 0, 0, 0, 0, 0x7f00, 0x0001])));
    assert!(ip_admitted(v6([0, 0, 0, 0, 0, 0, 0x0808, 0x0808])));
}

#[test]
fn decodes_and_revalidates_nat64_well_known() {
    // 64:ff9b::/96: inner last 32 bits revalidated
    assert!(!ip_admitted("64:ff9b::7f00:1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted(
        "64:ff9b::a9fe:a9fe".parse::<IpAddr>().unwrap()
    ));
    assert!(ip_admitted("64:ff9b::808:808".parse::<IpAddr>().unwrap()));
}

#[test]
fn blocks_nat64_rfc8215_and_teredo_wholesale() {
    // 64:ff9b:1::/48 blocked even with public-looking tail
    assert!(!ip_admitted(
        "64:ff9b:1::808:808".parse::<IpAddr>().unwrap()
    ));
    // 2001::/32 Teredo blocked wholesale
    assert!(!ip_admitted("2001::808:808".parse::<IpAddr>().unwrap()));
}

#[test]
fn decodes_and_revalidates_6to4() {
    // 2002:7f00:0001:: embeds 127.0.0.1 in bits 16-47
    assert!(!ip_admitted("2002:7f00:0001::".parse::<IpAddr>().unwrap()));
    // 2002:0808:0808:: embeds 8.8.8.8 - inner public, admitted
    assert!(ip_admitted("2002:0808:0808::".parse::<IpAddr>().unwrap()));
}

#[test]
fn blocks_ipv6_documentation_benchmark_discard() {
    assert!(!ip_admitted("2001:db8::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("2001:2::1".parse::<IpAddr>().unwrap()));
    assert!(!ip_admitted("100::1".parse::<IpAddr>().unwrap()));
}

#[test]
fn admits_public_ipv6() {
    assert!(ip_admitted(
        "2606:4700:4700::1111".parse::<IpAddr>().unwrap()
    ));
    assert!(ip_admitted("2a00:1450:4001::1".parse::<IpAddr>().unwrap()));
}

// ---------- magic byte verification ----------

#[test]
fn magic_matches_declared_types() {
    assert!(magic_matches("image/png", &PNG_BYTES));
    assert!(magic_matches("image/jpeg", &JPEG_BYTES));
    assert!(magic_matches("image/webp", &WEBP_BYTES));
    assert!(!magic_matches("image/png", &JPEG_BYTES));
    assert!(!magic_matches("image/jpeg", &PNG_BYTES));
    assert!(!magic_matches("image/webp", &PNG_BYTES));
}

pub const PNG_BYTES: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
pub const JPEG_BYTES: [u8; 3] = [0xff, 0xd8, 0xff];
pub const WEBP_BYTES: [u8; 12] = *b"RIFF\x00\x00\x00\x00WEBP";

// ---------- TLS loopback hop mechanics (V288 wiring) ----------

mod rustls_helper;

use rustls_helper::{Response, spawn_tls_server};

struct FixedResolver {
    port: u16,
}

impl Resolver for FixedResolver {
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let pinned = match host {
            "img.test" => vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port)],
            "multi.test" => vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), port),
            ],
            "empty.test" => vec![],
            _ => vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(10, 9, 9, 9)),
                port,
            )],
        };
        Ok(pinned)
    }
}

fn test_fetcher(port: u16, root: reqwest::tls::Certificate) -> ImageFetcher<FixedResolver> {
    ImageFetcher {
        resolver: FixedResolver { port },
        admit: |ip| ip.is_loopback() || ip_admitted(ip),
        root_cert: Some(root),
        hop_timeout: Duration::from_millis(800),
    }
}

fn png_response() -> Response {
    let mut body = PNG_BYTES.to_vec();
    body.extend_from_slice(b"\x00\x00\x00\x00");
    Response {
        status: 200,
        content_type: Some("image/png"),
        location: None,
        body,
    }
}

async fn start() -> (u16, reqwest::tls::Certificate, tokio::task::JoinHandle<()>) {
    spawn_tls_server(|_path, _host| png_response()).await
}

#[tokio::test]
async fn fetch_success_returns_mime_and_bytes() {
    let (port, root, _h) = start().await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/p.png").unwrap();
    let (mime, bytes) = f.fetch(&url).await.expect("must succeed");
    assert_eq!(mime, "image/png");
    assert!(bytes.starts_with(&PNG_BYTES));
}

#[tokio::test]
async fn content_type_params_stripped_and_case_insensitive() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 200,
        content_type: Some("Image/PNG; charset=binary"),
        location: None,
        body: PNG_BYTES.to_vec(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/p.png").unwrap();
    let (mime, _) = f.fetch(&url).await.expect("params stripped");
    assert_eq!(mime, "image/png");
}

#[tokio::test]
async fn magic_mismatch_omits() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 200,
        content_type: Some("image/png"),
        location: None,
        body: JPEG_BYTES.to_vec(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/p.png").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn disallowed_media_type_omits() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 200,
        content_type: Some("image/gif"),
        location: None,
        body: b"GIF89a".to_vec(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/g.gif").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn non_success_status_omits() {
    for status in [404u16, 500, 300] {
        let (port, root, _h) = spawn_tls_server(move |_, _| Response {
            status,
            content_type: Some("image/png"),
            location: None,
            body: PNG_BYTES.to_vec(),
        })
        .await;
        let f = test_fetcher(port, root);
        let url = Url::parse("https://img.test/p.png").unwrap();
        assert!(f.fetch(&url).await.is_none(), "status {status} must omit");
    }
}

#[tokio::test]
async fn redirect_chain_at_exact_cap_succeeds() {
    let (port, root, _h) = spawn_tls_server(|path, _| match path {
        "/start" => Response {
            status: 302,
            content_type: None,
            location: Some("/hop1".into()),
            body: vec![],
        },
        "/hop1" => Response {
            status: 302,
            content_type: None,
            location: Some("/hop2".into()),
            body: vec![],
        },
        "/hop2" => Response {
            status: 302,
            content_type: None,
            location: Some("/final.png".into()),
            body: vec![],
        },
        _ => png_response(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/start").unwrap();
    let (mime, _) = f
        .fetch(&url)
        .await
        .expect("exactly 3 redirects stays within cap");
    assert_eq!(mime, "image/png");
}

#[tokio::test]
async fn redirect_followed_across_307_and_relative() {
    let (port, root, _h) = spawn_tls_server(|path, _| match path {
        "/start" => Response {
            status: 307,
            content_type: None,
            location: Some("https://img.test/mid".into()),
            body: vec![],
        },
        "/mid" => Response {
            status: 301,
            content_type: None,
            location: Some("/end.png".into()),
            body: vec![],
        },
        _ => png_response(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/start").unwrap();
    let (mime, _) = f.fetch(&url).await.expect("redirect chain resolves");
    assert_eq!(mime, "image/png");
}

#[tokio::test]
async fn redirect_cap_enforced() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 302,
        content_type: None,
        location: Some("https://img.test/loop".into()),
        body: vec![],
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/loop").unwrap();
    assert!(f.fetch(&url).await.is_none(), "redirect loop must hit cap");
}

#[tokio::test]
async fn redirect_to_http_omits() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 302,
        content_type: None,
        location: Some("http://img.test/x.png".into()),
        body: vec![],
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/start").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn redirect_to_blocked_host_omits() {
    let (port, root, _h) = spawn_tls_server(|_, _| Response {
        status: 302,
        content_type: None,
        location: Some("https://internal.test/x.png".into()),
        body: vec![],
    })
    .await;
    let f = test_fetcher(port, root);
    // internal.test resolves to 10.9.9.9 in FixedResolver - blocked
    let url = Url::parse("https://img.test/start").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn mixed_resolution_answers_fail_closed() {
    let (port, root, _h) = start().await;
    let f = test_fetcher(port, root);
    // multi.test resolves to loopback + blocked 10.0.0.1: any blocked -> omit
    let url = Url::parse("https://multi.test/p.png").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn empty_resolution_omits() {
    let (port, root, _h) = start().await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://empty.test/p.png").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn oversized_body_omits_streaming() {
    let big = {
        let mut b = PNG_BYTES.to_vec();
        b.resize(MAX_IMAGE_BYTES + 1, 0u8);
        b
    };
    let (port, root, _h) = spawn_tls_server(move |_, _| Response {
        status: 200,
        content_type: Some("image/png"),
        location: None,
        body: big.clone(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/big.png").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn exact_cap_body_accepted() {
    let exact = {
        let mut b = PNG_BYTES.to_vec();
        b.resize(MAX_IMAGE_BYTES, 0u8);
        b
    };
    let len = exact.len();
    let (port, root, _h) = spawn_tls_server(move |_, _| Response {
        status: 200,
        content_type: Some("image/png"),
        location: None,
        body: exact.clone(),
    })
    .await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/big.png").unwrap();
    let (_, bytes) = f.fetch(&url).await.expect("exactly-at-cap accepted");
    assert_eq!(bytes.len(), len);
}

#[tokio::test]
async fn stalled_server_times_out_within_hop_budget() {
    let (port, root, _h) = spawn_tls_server(|_, _| png_response()).await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/stall").unwrap();
    let started = std::time::Instant::now();
    assert!(
        f.fetch(&url).await.is_none(),
        "stalled server must exhaust the hop budget"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "omission happens near the 800ms test budget, not the stall duration"
    );
}

#[tokio::test]
async fn userinfo_url_omits() {
    let (port, root, _h) = start().await;
    let f = test_fetcher(port, root);
    let url = Url::parse("https://user:pw@img.test/p.png").unwrap();
    assert!(f.fetch(&url).await.is_none());
}

#[tokio::test]
async fn explicit_non443_port_omits() {
    let (port, root, _h) = start().await;
    let f = test_fetcher(port, root);
    let url = Url::parse(&format!("https://img.test:{port}/p.png")).unwrap();
    assert!(f.fetch(&url).await.is_none());
}

/// Production-wiring proof: the production constructor wires the strict
/// admission set, system resolution, no injected trust root, and the
/// spec-pinned hop budget — seams never relax production validation (V284).
#[test]
fn production_wiring_uses_strict_validation() {
    let fetcher = ImageFetcher::production();
    assert!(fetcher.root_cert.is_none());
    assert_eq!(fetcher.hop_timeout, DEFAULT_HOP_TIMEOUT);
    assert_eq!(fetcher.hop_timeout, Duration::from_secs(10));
    assert!(!(fetcher.admit)(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    assert!(!(fetcher.admit)(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
    assert!(!(fetcher.admit)(IpAddr::V4(Ipv4Addr::new(
        169, 254, 169, 254
    ))));
    assert!(!(fetcher.admit)(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!((fetcher.admit)(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    assert!((fetcher.admit)(
        "2606:4700:4700::1111".parse::<IpAddr>().unwrap()
    ));
}

#[test]
fn encode_data_url_emits_mime_and_base64() {
    let url = encode_data_url("image/png", &PNG_BYTES);
    assert!(url.starts_with("data:image/png;base64,"));
    assert_eq!(url, "data:image/png;base64,iVBORw0KGgo=");
}

/// Direct-egress proof (V286): even with proxy environment variables set,
/// the per-hop client must not route through them. Correct wiring is immune
/// to the variables; a regression dropping `no_proxy` fails this test.
#[tokio::test]
async fn proxy_environment_is_never_honored() {
    let (port, root, _h) = start().await;
    // Safety: test process env mutation. Correct no_proxy clients are
    // unaffected by these variables, so parallel tests are undisturbed.
    unsafe {
        std::env::set_var("HTTPS_PROXY", "http://127.0.0.1:1");
        std::env::set_var("https_proxy", "http://127.0.0.1:1");
        std::env::set_var("ALL_PROXY", "http://127.0.0.1:1");
    }
    let f = test_fetcher(port, root);
    let url = Url::parse("https://img.test/p.png").unwrap();
    let result = f.fetch(&url).await;
    unsafe {
        std::env::remove_var("HTTPS_PROXY");
        std::env::remove_var("https_proxy");
        std::env::remove_var("ALL_PROXY");
    }
    assert!(
        result.is_some(),
        "fetch succeeds with a dead proxy env set - proxies never honored"
    );
}
