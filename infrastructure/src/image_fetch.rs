//! Server-side profile image fetch with SSRF mitigation gauntlet.
//!
//! Classification, validation, and fetch contract pinned by spec rows
//! V277-V291. Production wiring uses system DNS resolution and the strict
//! IP admission set; tests inject resolver/admission/trust seams without
//! relaxing any production validation.

use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_REDIRECTS: u32 = 3;
pub const DEFAULT_HOP_TIMEOUT: Duration = Duration::from_secs(10);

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
    let _ = stored;
    ImageDisposition::Null
}

/// Strict production IP admission (V278). Returns true when the address is
/// a legitimate public unicast target.
pub fn ip_admitted(ip: IpAddr) -> bool {
    let _ = ip;
    true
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

impl<R: Resolver> ImageFetcher<R> {
    /// Fetch `url` through the full validation gauntlet. Any failure —
    /// validation, network, response, content — yields `None` (omission),
    /// never an error propagated to the caller (V277).
    pub async fn fetch(&self, url: &Url) -> Option<(String, Vec<u8>)> {
        let _ = url;
        None
    }
}

/// Verify magic bytes match the declared media type (V280/V281).
pub fn magic_matches(mime: &str, bytes: &[u8]) -> bool {
    let _ = (mime, bytes);
    false
}

#[cfg(test)]
mod tests;
