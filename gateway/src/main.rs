use std::sync::Arc;
use std::time::Duration;

use rd_mcp::{cli, config::Config, http, manager::Manager, mcp, policy::AgentIdentity, tls};
use tokio_util::sync::CancellationToken;

fn main() {
    let cfg = Config::load().unwrap_or_else(|e| {
        eprintln!("rd-mcp: {e}");
        std::process::exit(2);
    });
    rd_mcp::proxy::init_cli_overrides(cfg.proxy.clone(), cfg.no_proxy.clone());
    if let Some(sock_path) = cfg.mcp_stdio.clone() {
        #[cfg(unix)]
        {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            if let Err(e) = rt.block_on(mcp::relay_stdio_to_unix_socket(&sock_path)) {
                eprintln!("rd-mcp: --mcp-stdio failed: {e}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        #[cfg(not(unix))]
        {
            let _ = sock_path;
            eprintln!("rd-mcp: --mcp-stdio is only supported on Unix platforms");
            std::process::exit(2);
        }
    }
    if cfg.mcp_config {
        let exe = std::env::current_exe().unwrap_or_else(|e| {
            eprintln!("rd-mcp: cannot find the path of the running executable: {e}");
            std::process::exit(2);
        });
        let client = cfg.mcp_config_client.as_deref().unwrap_or("generic");
        let tls = cfg.tls_cert.is_some() && cfg.tls_key.is_some();
        let http_target = cfg.mcp_http.then_some((cfg.listen, cfg.mcp_path.as_str(), tls));
        match cli::mcp_config_for_client(client, &exe, cfg.config.as_deref(), http_target) {
            Ok(out) => print!("{out}"),
            Err(e) => {
                eprintln!("rd-mcp: {e}");
                std::process::exit(2);
            }
        }
        std::process::exit(0);
    }
    if cfg.doctor {
        use std::io::Write;
        let ok = cli::doctor(&cfg, &mut std::io::stdout().lock());
        let _ = std::io::stdout().flush();
        std::process::exit(if ok { 0 } else { 1 });
    }
    if cfg.list_decision_models {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        cli::list_decision_models(&mut out);
        let _ = out.flush();
        std::process::exit(0);
    }
    if let Some(model_id) = cfg.download_decision_model.clone() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let models_dir = cfg.decision_model.models_dir_path();
        let res = rt.block_on(rd_mcp::decision::download_model(
            &model_id,
            cfg.decision_model.hf_repo.as_deref(),
            &models_dir,
            cfg.decision_model.download_base_url.as_deref(),
            false,
        ));
        match res {
            Ok(info) => {
                if info.already_present {
                    println!(
                        "decision model '{}' already present at {}",
                        info.model_id,
                        info.dir.display()
                    );
                } else {
                    println!(
                        "downloaded decision model '{}' ({}) -> {} ({} files, {} bytes)",
                        info.model_id,
                        info.hf_repo,
                        info.dir.display(),
                        info.files_downloaded,
                        info.bytes_downloaded
                    );
                }
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("rd-mcp: decision model download failed: {e}");
                std::process::exit(1);
            }
        }
    }
    if cfg.self_update {
        let mut opts = rd_mcp::self_update::SelfUpdateOptions::default();
        if let Some(r) = cfg.update_repo.clone() {
            opts.repo = r;
        }
        if let Some(u) = cfg.update_url.clone() {
            opts.base_url = Some(u);
        }
        opts.target_version = cfg.self_update_version.clone();
        opts.check_only = cfg.self_update_check;
        opts.force = cfg.self_update_force;
        opts.from_archive = cfg.self_update_from.clone();
        opts.install_to = cfg.install_to.clone();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let mut stdout = std::io::stdout().lock();
        let res = rt.block_on(rd_mcp::self_update::run(opts, &mut stdout));
        use std::io::Write;
        let _ = stdout.flush();
        if let Err(e) = res {
            eprintln!("rd-mcp: self-update failed: {e}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    let socket_only = cfg.mcp_socket.is_some() && !cfg.http && !cfg.mcp_http && !cfg.mcp;
    if !cfg.mcp && !socket_only {
        let policy = rd_mcp::policy::PolicyRegistry::build(&cfg.token, &cfg.agents).unwrap_or_else(|e| {
            eprintln!("rd-mcp: {e}");
            std::process::exit(2);
        });
        if !policy.has_any_http_token() && cfg.rustdesk_api_url.is_none() {
            eprintln!("rd-mcp: RDAI_TOKEN is not set (and no [[agents]] tokens or --rustdesk-api-url are configured); refusing to start");
            std::process::exit(2);
        }
    } else if let Some(agent_name) = cfg.agent.as_deref() {
        let policy = rd_mcp::policy::PolicyRegistry::build(&cfg.token, &cfg.agents).unwrap_or_else(|e| {
            eprintln!("rd-mcp: {e}");
            std::process::exit(2);
        });
        if policy.by_name(agent_name).is_none() {
            eprintln!("rd-mcp: --agent '{agent_name}' not found in [[agents]] of --config");
            std::process::exit(2);
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .expect("tokio runtime");
    if let Err(e) = runtime.block_on(run(cfg)) {
        eprintln!("rd-mcp: {e}");
        std::process::exit(1);
    }
}

const SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

async fn wait_for_shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => "SIGINT",
                    _ = sigterm.recv() => "SIGTERM",
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "failed to install SIGTERM handler; falling back to SIGINT");
                let _ = tokio::signal::ctrl_c().await;
                "SIGINT"
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "SIGINT"
    }
}

async fn close_all_on_shutdown(manager: &Manager) {
    match tokio::time::timeout(
        SHUTDOWN_CLOSE_TIMEOUT,
        manager.close_all_for(&AgentIdentity::Admin, "server shutdown"),
    )
    .await
    {
        Ok(closed) => {
            tracing::info!(closed, "shutdown cleanup finalized all sessions");
        }
        Err(_) => {
            tracing::warn!(
                timeout_s = SHUTDOWN_CLOSE_TIMEOUT.as_secs(),
                "timed out waiting for sessions to close during shutdown"
            );
        }
    }
}

async fn run(cfg: Config) -> Result<(), String> {
    let mcp_mode = cfg.is_mcp();
    let stdio_agent = cfg.agent.clone();
    let mcp_socket = cfg.mcp_socket.clone();
    let socket_only = mcp_socket.is_some() && !cfg.http && !cfg.mcp_http && !mcp_mode;
    let tls_pair = match (&cfg.tls_cert, &cfg.tls_key) {
        (Some(c), Some(k)) => Some((c.clone(), k.clone())),
        _ => None,
    };
    let manager = Arc::new(Manager::new(cfg)?);
    if let Some(api) = manager.rustdesk_api() {
        api.warm_up();
    }
    if let Some(dc) = manager.decision_client() {
        dc.warm_up();
        if !dc.config().auto_download {
            if let Err(e) = dc.verify_local_model_cache() {
                tracing::warn!(error = %e, "local decision model cache check failed");
            }
        }
        match dc.ensure_local_model().await {
            Ok(Some(info)) if !info.already_present => {
                tracing::info!(
                    model = %info.model_id,
                    dir = %info.dir.display(),
                    files = info.files_downloaded,
                    bytes = info.bytes_downloaded,
                    "downloaded local decision model"
                );
            }
            Ok(_) => {}
            Err(e) => {
                return Err(format!("decision_model auto_download failed: {e}"));
            }
        }
    }
    manager.adopt_running_clients().await;
    tokio::spawn(manager.clone().reaper());
    let local_actor = match stdio_agent.as_deref() {
        Some(name) => manager
            .policy()
            .by_name(name)
            .ok_or_else(|| format!("--agent '{name}' not found in [[agents]]"))?,
        None => AgentIdentity::Admin,
    };

    let shutdown = CancellationToken::new();
    {
        let token = shutdown.clone();
        tokio::spawn(async move {
            let sig = wait_for_shutdown_signal().await;
            tracing::info!(signal = sig, "shutdown signal received; starting graceful shutdown");
            token.cancel();
        });
    }

    if mcp_mode {
        if let Err(e) = mcp::Gateway::with_actor(manager, local_actor)
            .run_with_shutdown(shutdown)
            .await
        {
            eprintln!("rd-mcp: {e}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }

    #[cfg(unix)]
    let mut unix_socket_task: Option<tokio::task::JoinHandle<()>> = None;

    if let Some(sock_path) = mcp_socket {
        #[cfg(unix)]
        {
            if socket_only {
                println!("LISTENING unix:{}", sock_path.display());
                use std::io::Write;
                let _ = std::io::stdout().flush();
                let res = mcp::Gateway::serve_unix_socket_with_shutdown(
                    manager.clone(),
                    local_actor,
                    &sock_path,
                    shutdown,
                )
                .await;
                close_all_on_shutdown(&manager).await;
                return res;
            }
            let mgr = manager.clone();
            let actor = local_actor.clone();
            let sock_shutdown = shutdown.clone();
            unix_socket_task = Some(tokio::spawn(async move {
                if let Err(e) = mcp::Gateway::serve_unix_socket_with_shutdown(
                    mgr,
                    actor,
                    &sock_path,
                    sock_shutdown,
                )
                .await
                {
                    tracing::error!(error = %e, "MCP Unix socket server exited");
                }
            }));
        }
        #[cfg(not(unix))]
        {
            let _ = sock_path;
            return Err("--mcp-socket is only supported on Unix platforms".into());
        }
    }
    let tls_acceptor = match tls_pair {
        Some((cert, key)) => Some(tls::build_tls_acceptor(&cert, &key)?),
        None => None,
    };
    let listener = tokio::net::TcpListener::bind(manager.config().listen)
        .await
        .map_err(|e| format!("cannot listen on {}: {e}", manager.config().listen))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    println!("LISTENING {local}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let router = http::router_with_shutdown(manager.clone(), shutdown.clone());
    let server_res = if let Some(acceptor) = tls_acceptor {
        tls::serve_tls_with_shutdown(listener, router, acceptor, shutdown.clone()).await
    } else {
        axum::serve(listener, router)
            .with_graceful_shutdown(shutdown.clone().cancelled_owned())
            .await
            .map_err(|e| e.to_string())
    };
    shutdown.cancel();
    #[cfg(unix)]
    if let Some(handle) = unix_socket_task {
        let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
    }
    close_all_on_shutdown(&manager).await;
    server_res
}
