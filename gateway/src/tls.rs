//! Built-in optional TLS (`--tls-cert` + `--tls-key`) using `tokio-rustls` + `hyper-util`.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use rustls::ServerConfig;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tower::Service;

#[allow(deprecated)]
pub fn build_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<TlsAcceptor, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cert_file = File::open(cert_path)
        .map_err(|e| format!("cannot open --tls-cert {}: {e}", cert_path.display()))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("cannot parse --tls-cert {}: {e}", cert_path.display()))?;
    if certs.is_empty() {
        return Err(format!("no certificates found in {}", cert_path.display()));
    }

    let key_file = File::open(key_path)
        .map_err(|e| format!("cannot open --tls-key {}: {e}", key_path.display()))?;
    let mut key_reader = BufReader::new(key_file);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("cannot parse --tls-key {}: {e}", key_path.display()))?
        .ok_or_else(|| format!("no private key found in {}", key_path.display()))?;

    let mut cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol config error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("invalid TLS cert/key: {e}"))?;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

const TLS_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const TLS_MAX_CONCURRENT_CONNS: usize = 256;
const TLS_SHUTDOWN_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn serve_tls(listener: TcpListener, app: Router, acceptor: TlsAcceptor) -> Result<(), String> {
    serve_tls_with_shutdown(listener, app, acceptor, CancellationToken::new()).await
}

pub async fn serve_tls_with_shutdown(
    listener: TcpListener,
    app: Router,
    acceptor: TlsAcceptor,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let conn_limit = Arc::new(tokio::sync::Semaphore::new(TLS_MAX_CONCURRENT_CONNS));
    loop {
        let (stream, _peer) = tokio::select! {
            _ = shutdown.cancelled() => {
                tracing::info!("TLS listener shutting down");
                break;
            }
            res = listener.accept() => match res {
                Ok(pair) => pair,
                Err(e) => {
                    tracing::warn!(error = %e, "TLS accept error; retrying");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            }
        };
        let Ok(permit) = conn_limit.clone().try_acquire_owned() else {
            tracing::warn!("TLS connection limit ({TLS_MAX_CONCURRENT_CONNS}) reached; dropping connection");
            drop(stream);
            continue;
        };
        let acceptor = acceptor.clone();
        let service = app.clone();
        let conn_shutdown = shutdown.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let tls_stream = tokio::select! {
                _ = conn_shutdown.cancelled() => return,
                res = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream)) => match res {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => {
                        tracing::debug!(error = %e, "TLS handshake failed");
                        return;
                    }
                    Err(_) => {
                        tracing::debug!("TLS handshake timed out");
                        return;
                    }
                }
            };
            let io = TokioIo::new(tls_stream);
            let hyper_svc = hyper::service::service_fn(move |req: hyper::Request<Incoming>| {
                let mut svc = service.clone();
                async move { svc.call(req).await }
            });
            let mut builder = Builder::new(TokioExecutor::new());
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(std::time::Duration::from_secs(15));
            builder
                .http2()
                .timer(TokioTimer::new())
                .keep_alive_interval(std::time::Duration::from_secs(30))
                .keep_alive_timeout(std::time::Duration::from_secs(15));
            let conn = builder.serve_connection_with_upgrades(io, hyper_svc);
            tokio::pin!(conn);
            tokio::select! {
                res = conn.as_mut() => {
                    if let Err(e) = res {
                        tracing::debug!(error = %e, "TLS connection closed");
                    }
                }
                _ = conn_shutdown.cancelled() => {
                    conn.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(TLS_SHUTDOWN_DRAIN_TIMEOUT, conn.as_mut()).await;
                }
            }
        });
    }
    let _ = tokio::time::timeout(
        TLS_SHUTDOWN_DRAIN_TIMEOUT,
        conn_limit.acquire_many(TLS_MAX_CONCURRENT_CONNS as u32),
    )
    .await;
    Ok(())
}
