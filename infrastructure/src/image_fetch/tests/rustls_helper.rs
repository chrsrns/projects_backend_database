//! Loopback TLS server harness for fetch-mechanics tests (V288 wiring).
//! Generates a self-signed cert for the fake hostnames, serves canned
//! responses, and hands back the port plus the client trust root.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

pub struct Response {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

pub async fn spawn_tls_server<H>(
    handler: H,
) -> (u16, reqwest::tls::Certificate, tokio::task::JoinHandle<()>)
where
    H: Fn(&str, &str) -> Response + Send + Sync + 'static,
{
    let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let names = vec![
        "img.test".to_string(),
        "multi.test".to_string(),
        "empty.test".to_string(),
        "internal.test".to_string(),
    ];
    let rcgen::CertifiedKey { cert, key_pair } = rcgen::generate_simple_self_signed(names).unwrap();
    let cert_der: CertificateDer<'static> = cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der.clone()], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = reqwest::tls::Certificate::from_der(cert_der.as_ref()).unwrap();

    let handler = std::sync::Arc::new(handler);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let handler = handler.clone();
            tokio::spawn(async move {
                serve_conn(stream, acceptor, handler).await;
            });
        }
    });

    (port, root, handle)
}

async fn serve_conn<H>(
    stream: tokio::net::TcpStream,
    acceptor: TlsAcceptor,
    handler: std::sync::Arc<H>,
) where
    H: Fn(&str, &str) -> Response + Send + Sync + 'static,
{
    let Ok(mut tls) = acceptor.accept(stream).await else {
        return;
    };
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return;
        }
        match tls.read(&mut chunk).await {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let path = request_line.split_whitespace().nth(1).unwrap_or("/");
    let host = lines
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("host:")
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_default();

    if path.starts_with("/stall") {
        // Simulate a stalled server: TLS completes, response never arrives.
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    }
    let resp = handler(path, &host);

    let reason = match resp.status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "X",
    };
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nconnection: close\r\ncontent-length: {}\r\n",
        resp.status,
        reason,
        resp.body.len()
    );
    if let Some(ct) = resp.content_type {
        out.push_str(&format!("content-type: {}\r\n", ct));
    }
    if let Some(loc) = &resp.location {
        out.push_str(&format!("location: {}\r\n", loc));
    }
    out.push_str("\r\n");
    if tls.write_all(out.as_bytes()).await.is_err() {
        return;
    }
    let _ = tls.write_all(&resp.body).await;
    let _ = tls.flush().await;
    let _ = tls.shutdown().await;
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}
