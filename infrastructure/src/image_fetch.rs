//! Server-side profile image fetch with SSRF mitigation gauntlet.
//!
//! Classification, validation, and fetch contract pinned by spec rows
//! V277-V291. Production wiring uses system DNS resolution and the strict
//! IP admission set; tests inject resolver/admission/trust seams without
//! relaxing any production validation.

use base64::Engine;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_TYPE, LOCATION};
use reqwest::{Client, StatusCode, Url};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_REDIRECTS: u32 = 3;
pub const DEFAULT_HOP_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const MEDIA_TYPES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];

/// Disposition of a stored `profile_image_url` value (V287, V291).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageDisposition {
    /// Absolute `https:` URL — fetch and embed server-side.
    Fetch(Url),
    /// `data:` URL or renderer-relative path — passed through verbatim.
    PassThrough,
    /// Anything else — nulled in renderer input.
    Null,
}

/// Classify a stored value on its trimmed form via real URL parsing (V291).
pub fn classify_profile_image_url(stored: &str) -> ImageDisposition {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return ImageDisposition::Null;
    }
    if trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
        return ImageDisposition::Null;
    }
    match Url::parse(trimmed) {
        Ok(url) => match url.scheme() {
            // WHATWG parsing normalizes the scheme to lowercase.
            "https" => ImageDisposition::Fetch(url),
            "data" => ImageDisposition::PassThrough,
            _ => ImageDisposition::Null,
        },
        // Unparseable as absolute URL: renderer-relative path.
        Err(_) => ImageDisposition::PassThrough,
    }
}

/// Strict production IP admission (V278). Returns true only for legitimate
/// public unicast targets; every special-use range is blocked, with
/// fixed-position IPv4-embedded forms decoded and revalidated.
pub fn ip_admitted(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_admitted(v4),
        IpAddr::V6(v6) => ipv6_admitted(v6),
    }
}

fn ipv4_admitted(a: Ipv4Addr) -> bool {
    let o = a.octets();
    !(o[0] == 0 // 0.0.0.0/8 "this host on this network"
        || o[0] == 10 // RFC1918
        || o[0] == 127 // loopback
        || (o[0] == 169 && o[1] == 254) // link-local incl. cloud metadata
        || (o[0] == 172 && (16..=31).contains(&o[1])) // RFC1918
        || (o[0] == 192 && o[1] == 168) // RFC1918
        || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT RFC6598
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 IETF protocol assignments
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // benchmarking
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3
        || o[0] >= 224) // multicast 224/4 + reserved 240/4 incl. broadcast
}

fn ipv6_admitted(a: Ipv6Addr) -> bool {
    if a.is_unspecified() || a.is_loopback() {
        return false;
    }
    let s = a.segments();

    // ::ffff:0:0/96 IPv4-mapped — decode last 32 bits and revalidate.
    if let Some(v4) = a.to_ipv4_mapped() {
        return ipv4_admitted(v4);
    }
    // ::/96 IPv4-compatible — fixed-position decode of last 32 bits.
    if s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 {
        return ipv4_admitted(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            (s[6] & 0xff) as u8,
            (s[7] >> 8) as u8,
            (s[7] & 0xff) as u8,
        ));
    }
    // 64:ff9b::/96 NAT64 well-known — fixed-position decode of last 32 bits.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0 {
        return ipv4_admitted(Ipv4Addr::new(
            (s[6] >> 8) as u8,
            (s[6] & 0xff) as u8,
            (s[7] >> 8) as u8,
            (s[7] & 0xff) as u8,
        ));
    }
    // 64:ff9b:1::/48 RFC8215 — position/encoding unrecoverable without
    // operator config; blocked wholesale.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001 {
        return false;
    }
    // 2002::/16 6to4 — decode bits 16-47 as embedded IPv4 and revalidate.
    if s[0] == 0x2002 {
        return ipv4_admitted(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            (s[1] & 0xff) as u8,
            (s[2] >> 8) as u8,
            (s[2] & 0xff) as u8,
        ));
    }
    !(s[0] == 0x2001
        && (s[1] == 0x0000 // 2001::/32 Teredo — wholesale, encoding unrecoverable
            || s[1] == 0xdb8 // documentation
            || (s[1] == 0x0002 && s[2] == 0)) // benchmarking 2001:2::/48
        || (s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0) // 100::/64 discard-only
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local
        || (s[0] & 0xff00) == 0xff00) // ff00::/8 multicast
}

/// Verify magic bytes match the declared media type (V280/V281).
pub fn magic_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "image/png" => bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        "image/webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// DNS resolution seam (V284). Production implementation uses system DNS.
pub trait Resolver: Send + Sync {
    fn lookup(
        &self,
        host: &str,
        port: u16,
    ) -> impl std::future::Future<Output = std::io::Result<Vec<SocketAddr>>> + Send;
}

/// Production resolver backed by `tokio::net::lookup_host`.
pub struct SystemResolver;

impl Resolver for SystemResolver {
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
        Ok(addrs)
    }
}

/// Fetcher with injectable seams. Production construction via
/// [`ImageFetcher::production`]; tests substitute loopback wiring (V288).
pub struct ImageFetcher<R: Resolver> {
    pub resolver: R,
    pub admit: fn(IpAddr) -> bool,
    pub root_cert: Option<reqwest::tls::Certificate>,
    pub hop_timeout: Duration,
}

impl ImageFetcher<SystemResolver> {
    pub fn production() -> Self {
        ImageFetcher {
            resolver: SystemResolver,
            admit: ip_admitted,
            root_cert: None,
            hop_timeout: DEFAULT_HOP_TIMEOUT,
        }
    }
}

enum Hop {
    Success(String, Vec<u8>),
    Redirect(Url),
}

impl<R: Resolver> ImageFetcher<R> {
    /// Fetch `url` through the full validation gauntlet. Any failure —
    /// validation, network, response, content — yields `None` (omission),
    /// never an error propagated to the caller (V277). At most
    /// [`MAX_REDIRECTS`] redirects are followed; every hop is revalidated.
    pub async fn fetch(&self, url: &Url) -> Option<(String, Vec<u8>)> {
        let mut current = url.clone();
        for hop_index in 0..=MAX_REDIRECTS {
            match self.fetch_hop(&current).await {
                Some(Hop::Success(mime, bytes)) => return Some((mime, bytes)),
                Some(Hop::Redirect(next)) => {
                    if hop_index == MAX_REDIRECTS {
                        log::info!("image fetch omission: redirect cap reached");
                        return None;
                    }
                    current = next;
                }
                None => return None,
            }
        }
        None
    }

    /// One request hop with the full budget covering DNS resolution,
    /// connect, TLS, and transfer (V280).
    async fn fetch_hop(&self, url: &Url) -> Option<Hop> {
        match tokio::time::timeout(self.hop_timeout, self.hop_inner(url)).await {
            Ok(hop) => hop,
            Err(_) => {
                log::info!("image fetch omission: hop budget exhausted");
                None
            }
        }
    }

    async fn hop_inner(&self, url: &Url) -> Option<Hop> {
        // Scheme, port, and userinfo validation for every hop (V278).
        if url.scheme() != "https" {
            log::info!("image fetch omission: non-https hop target");
            return None;
        }
        if url.port_or_known_default() != Some(443) {
            log::info!("image fetch omission: non-443 effective port");
            return None;
        }
        if !url.username().is_empty() || url.password().is_some() {
            log::info!("image fetch omission: userinfo in hop target");
            return None;
        }
        let Some(host) = url.host() else {
            log::info!("image fetch omission: hostless hop target");
            return None;
        };

        // Resolution and admission. IP literals validate identically and
        // connect directly; domain names resolve through the seam with
        // fail-closed mixed answers (V282).
        let pinned: Vec<SocketAddr> = match host {
            url::Host::Ipv4(v4) => {
                let ip = IpAddr::V4(v4);
                if !(self.admit)(ip) {
                    log::info!("image fetch omission: blocked IP literal");
                    return None;
                }
                vec![SocketAddr::new(ip, 443)]
            }
            url::Host::Ipv6(v6) => {
                let ip = IpAddr::V6(v6);
                if !(self.admit)(ip) {
                    log::info!("image fetch omission: blocked IP literal");
                    return None;
                }
                vec![SocketAddr::new(ip, 443)]
            }
            url::Host::Domain(domain) => {
                let Ok(addrs) = self.resolver.lookup(domain, 443).await else {
                    log::info!("image fetch omission: resolution error");
                    return None;
                };
                if addrs.is_empty() {
                    log::info!("image fetch omission: empty resolution");
                    return None;
                }
                if addrs.iter().any(|a| !(self.admit)(a.ip())) {
                    log::info!("image fetch omission: resolution contains blocked address");
                    return None;
                }
                addrs
            }
        };

        // Per-hop client with pinned resolution, direct egress, no proxy,
        // redirects disabled — each hop is revalidated manually (V279/V282).
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(self.hop_timeout);
        if let url::Host::Domain(domain) = host {
            builder = builder.resolve_to_addrs(domain, &pinned);
        }
        if let Some(cert) = &self.root_cert {
            builder = builder.add_root_certificate(cert.clone());
        }
        let Ok(client) = builder.build() else {
            log::info!("image fetch omission: client construction failed");
            return None;
        };

        let Ok(response) = client
            .get(url.clone())
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .await
        else {
            log::info!("image fetch omission: connect/TLS/request failure");
            return None;
        };

        let status = response.status();
        if status.is_redirection() {
            if !matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            ) {
                log::info!("image fetch omission: unsupported redirect status");
                return None;
            }
            let Some(location) = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
            else {
                log::info!("image fetch omission: unparseable redirect location");
                return None;
            };
            let Ok(next) = url.join(location.trim()) else {
                log::info!("image fetch omission: unresolvable redirect target");
                return None;
            };
            return Some(Hop::Redirect(next));
        }
        if !status.is_success() {
            log::info!("image fetch omission: non-success status");
            return None;
        }

        // Media type parsed case-insensitively, parameters stripped (V280).
        let Some(content_type) = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
        else {
            log::info!("image fetch omission: missing or unparseable content type");
            return None;
        };
        let mime = content_type.split(';').next()?.trim().to_ascii_lowercase();
        if !MEDIA_TYPES.contains(&mime.as_str()) {
            log::info!("image fetch omission: disallowed media type");
            return None;
        }

        // Streamed body with the 2 MiB cap enforced during transfer (V280).
        let mut body: Vec<u8> = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let Ok(chunk) = chunk else {
                log::info!("image fetch omission: stream error mid-transfer");
                return None;
            };
            if body.len() + chunk.len() > MAX_IMAGE_BYTES {
                log::info!("image fetch omission: size cap exceeded");
                return None;
            }
            body.extend_from_slice(&chunk);
        }

        if !magic_matches(&mime, &body) {
            log::info!("image fetch omission: magic bytes mismatch");
            return None;
        }
        Some(Hop::Success(mime, body))
    }
}

/// Encode fetched bytes as the renderer-consumable data URL (V281).
pub fn encode_data_url(mime: &str, bytes: &[u8]) -> String {
    format!(
        "data:{};base64,{}",
        mime,
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

#[cfg(test)]
mod tests;
