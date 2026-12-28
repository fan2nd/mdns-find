#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod discovery;
mod proxy;
#[cfg(target_os = "macos")]
mod resident;
mod tls;

use anyhow::{Context, Result};
use axum::{
    Router,
    http::header,
    response::{
        Html, Sse,
        sse::{Event, KeepAlive},
    },
    routing::get,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use std::{convert::Infallible, path::PathBuf, time::Duration};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_stream::{StreamExt, wrappers::WatchStream};

fn config_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let mut dir = exe.parent().context("无法定位程序目录")?;
    if dir.ends_with("Contents/MacOS")
        && let Some(app) = dir.ancestors().nth(2)
        && app.extension().is_some_and(|ext| ext == "app")
    {
        dir = app.parent().context("无法定位应用目录")?;
    }
    Ok(dir.join("config"))
}

fn page(rx: proxy::Routes) -> Router {
    Router::new()
        .route(
            "/help",
            get(|| async { Html(include_str!("../web/src/help.html")) }),
        )
        .route(
            "/",
            get(|| async { Html(include_str!("../web/dist/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../web/dist/app.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../web/dist/style.css"),
                )
            }),
        )
        .route(
            "/icon.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../assets/MdnsFind.svg"),
                )
            }),
        )
        .route(
            "/events",
            get(move || async move {
                Sse::new(
                    WatchStream::new(rx)
                        .map(|json| Ok::<_, Infallible>(Event::default().data(&json.json))),
                )
                .keep_alive(KeepAlive::default())
            }),
        )
}

async fn https(listener: TcpListener, acceptor: TlsAcceptor, app: Router) -> std::io::Result<()> {
    loop {
        let (socket, _) = listener.accept().await?;
        let tls = acceptor.clone();
        let service = TowerToHyperService::new(app.clone());
        tokio::spawn(async move {
            if let Ok(Ok(stream)) =
                tokio::time::timeout(Duration::from_secs(10), tls.accept(socket)).await
            {
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            }
        });
    }
}

async fn start() -> Result<tokio::task::JoinHandle<std::io::Result<()>>> {
    let http = TcpListener::bind("[::]:80")
        .await
        .context("无法监听 HTTP 80")?;
    let secure = TcpListener::bind("[::]:443")
        .await
        .context("无法监听 HTTPS 443")?;
    let dir = config_dir()?;
    let acceptor = tls::prepare(&dir).with_context(|| format!("加载证书失败 {}", dir.display()))?;
    let routes = proxy::start(discovery::start()).await?;
    let app = page(routes.clone());
    let gateway = proxy::http(app.clone(), routes);
    Ok(tokio::spawn(async move {
        tokio::select! {
            result=axum::serve(http,gateway)=>result,
            result=https(secure,acceptor,app)=>result,
        }
    }))
}

fn run(headless: bool) -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let task = runtime.block_on(start())?;
    #[cfg(target_os = "macos")]
    if !headless {
        return resident::run(&runtime, task);
    }
    println!("MdnsFind  http://localhost/  https://localhost/");
    runtime.block_on(async {
        tokio::select! {
            result=task=>result??,
            result=tokio::signal::ctrl_c()=>result?,
        }
        Ok(())
    })
}

fn main() -> std::process::ExitCode {
    let headless =
        !cfg!(target_os = "macos") || std::env::args_os().nth(1).is_some_and(|s| s == "service");
    if let Err(err) = run(headless) {
        eprintln!("{err:#}");
        #[cfg(target_os = "macos")]
        if !headless {
            rfd::MessageDialog::new()
                .set_title("MdnsFind")
                .set_level(rfd::MessageLevel::Error)
                .set_description(format!("{err:#}"))
                .show();
        }
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
