//! Shared HTTP transport for the MCP server.
//!
//! Both the standalone `aximar-mcp` binary and the Tauri GUI app use this
//! module to serve MCP over Streamable HTTP.  Callers are responsible for
//! constructing the server, binding the [`TcpListener`], and providing a
//! [`CancellationToken`] for graceful shutdown.
//!
//! The transport runs in one of two [`HttpMode`]s. Stateful mode (the
//! default) issues an `Mcp-Session-Id` on `initialize` and requires it on
//! later requests. Stateless mode serves each POST on its own, with a JSON
//! response, for a front that forwards one call at a time. Either way every
//! request reaches a clone of the same server, so the clones share one
//! notebook registry and Maxima sessions outlive the MCP requests.

use std::sync::Arc;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use rmcp::handler::server::ServerHandler;
use rmcp::transport::streamable_http_server::{
    session::{local::LocalSessionManager, never::NeverSessionManager},
    StreamableHttpServerConfig, StreamableHttpService,
};
use tokio_util::sync::CancellationToken;

/// How the HTTP transport treats MCP sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HttpMode {
    /// Issue an `Mcp-Session-Id` on `initialize` and require it afterwards.
    /// Responses stream as server-sent events.
    #[default]
    Stateful,
    /// Serve each POST on its own: no `Mcp-Session-Id`, no `initialize`
    /// needed first, and a JSON response. rmcp hands each request to a fresh
    /// server clone through `serve_directly`, which skips the handshake.
    Stateless,
}

/// rmcp's config for this server. On loopback, rmcp accepts only loopback
/// `Host` headers, which stops DNS rebinding. A server on another address
/// was bound there on purpose (`--address`, or the app's listen address), so
/// it accepts any `Host` and relies on the bearer token.
fn server_config(
    mode: HttpMode,
    loopback: bool,
    ct: CancellationToken,
) -> StreamableHttpServerConfig {
    let stateless = mode == HttpMode::Stateless;
    let config = StreamableHttpServerConfig::default()
        .with_stateful_mode(!stateless)
        .with_json_response(stateless)
        .with_cancellation_token(ct);
    if loopback {
        config
    } else {
        config.disable_allowed_hosts()
    }
}

/// Serve an MCP server over HTTP in stateful mode.
///
/// - `server` — a fully configured MCP server implementing [`ServerHandler`]
/// - `listener` — a bound [`TcpListener`] (caller controls address/port)
/// - `token` — bearer token for authentication; `None` disables auth
/// - `ct` — cancellation token for graceful shutdown
pub async fn serve_mcp_http<S>(
    server: S,
    listener: tokio::net::TcpListener,
    token: Option<String>,
    ct: CancellationToken,
) -> anyhow::Result<()>
where
    S: ServerHandler + Clone + Send + Sync + 'static,
{
    serve_mcp_http_with_mode(server, listener, token, ct, HttpMode::Stateful).await
}

/// Serve an MCP server over HTTP in the given [`HttpMode`]. The arguments
/// are as for [`serve_mcp_http`].
pub async fn serve_mcp_http_with_mode<S>(
    server: S,
    listener: tokio::net::TcpListener,
    token: Option<String>,
    ct: CancellationToken,
    mode: HttpMode,
) -> anyhow::Result<()>
where
    S: ServerHandler + Clone + Send + Sync + 'static,
{
    let loopback = listener.local_addr()?.ip().is_loopback();
    let config = server_config(mode, loopback, ct.child_token());
    let factory = move || Ok(server.clone());
    let router = match mode {
        HttpMode::Stateful => axum::Router::new().nest_service(
            "/mcp",
            StreamableHttpService::new(factory, Arc::new(LocalSessionManager::default()), config),
        ),
        // rmcp never consults the session manager in stateless mode.
        HttpMode::Stateless => axum::Router::new().nest_service(
            "/mcp",
            StreamableHttpService::new(factory, Arc::new(NeverSessionManager::default()), config),
        ),
    };

    let router = if let Some(ref token) = token {
        let expected = format!("Bearer {token}");
        router.layer(axum::middleware::from_fn(
            move |req: Request, next: Next| {
                let expected = expected.clone();
                async move {
                    let auth = req
                        .headers()
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok());
                    match auth {
                        Some(v) if v == expected => Ok(next.run(req).await),
                        _ => Err(StatusCode::UNAUTHORIZED),
                    }
                }
            },
        ))
    } else {
        router
    };

    axum::serve(listener, router)
        .with_graceful_shutdown(async move { ct.cancelled_owned().await })
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_servers_accept_only_loopback_hosts() {
        let config = server_config(HttpMode::Stateful, true, CancellationToken::new());
        assert!(config.stateful_mode);
        assert!(config.allowed_hosts.iter().any(|h| h == "localhost"));
        assert!(config
            .allowed_hosts
            .iter()
            .all(|h| ["localhost", "127.0.0.1", "::1"].contains(&h.as_str())));
    }

    #[test]
    fn servers_on_other_addresses_accept_any_host() {
        let config = server_config(HttpMode::Stateful, false, CancellationToken::new());
        assert!(config.stateful_mode);
        assert!(config.allowed_hosts.is_empty());
    }

    #[test]
    fn stateful_mode_streams_events() {
        let config = server_config(HttpMode::Stateful, true, CancellationToken::new());
        assert!(config.stateful_mode);
        assert!(!config.json_response);
    }

    #[test]
    fn stateless_mode_answers_with_json() {
        let config = server_config(HttpMode::Stateless, true, CancellationToken::new());
        assert!(!config.stateful_mode);
        assert!(config.json_response);
        assert!(config.allowed_hosts.iter().any(|h| h == "localhost"));
    }
}
