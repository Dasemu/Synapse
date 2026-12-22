//! A server whose certificate comes from a private CA (homelabs).

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::sync::Arc;
use synapse_caldav::{Credentials, DavClient, Error};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::{TlsAcceptor, rustls};

const CA: &[u8] = include_bytes!("fixtures/ca.pem");
const CERT: &[u8] = include_bytes!("fixtures/server.pem");
// Test-only key, for a certificate valid for 127.0.0.1.
const KEY: &[u8] = include_bytes!("fixtures/server.key");

/// Answers every request with 401, so reaching it means TLS succeeded.
async fn server() -> String {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_slice(CERT).unwrap()],
        PrivateKeyDer::from_pem_slice(KEY).unwrap(),
    )
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(sock).await else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let _ = tls.read(&mut buf).await;
                let _ = tls
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                let _ = tls.shutdown().await;
            });
        }
    });
    url
}

fn creds() -> Credentials {
    Credentials {
        username: "u".into(),
        password: "p".into(),
    }
}

#[tokio::test]
async fn private_ca_is_trusted_only_when_given() {
    let url = server().await;
    let plain = DavClient::new(&url, creds()).unwrap().discover().await;
    assert!(matches!(plain, Err(Error::Http(_))), "{plain:?}");
    let trusted = DavClient::with_ca(&url, creds(), Some(CA))
        .unwrap()
        .discover()
        .await;
    assert!(
        matches!(trusted, Err(Error::Status { status: 401, .. })),
        "{trusted:?}"
    );
}

#[test]
fn bad_ca_files_and_urls_with_credentials_are_refused() {
    for pem in [&b"not a certificate"[..], b""] {
        let r = DavClient::with_ca("https://example.org", creds(), Some(pem));
        assert!(matches!(r, Err(Error::Tls(_))));
    }
    assert!(DavClient::new("https://u:secret@example.org", creds()).is_err());
    assert!(DavClient::new("ftp://example.org", creds()).is_err());
}
