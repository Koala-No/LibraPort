mod codec;
#[cfg(test)]
mod gateway_tests;
mod host;
mod ingress;
mod judge;
mod metrics;
mod output;
mod room;
mod transport;
mod vault;
mod wire;
mod worktree;
use anyhow::{Context, Result, ensure};
use axum::{response::IntoResponse, serve::ListenerExt};
use room::Hub;
static ASSETS: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

async fn embedded(uri: axum::http::Uri) -> axum::response::Response {
    let path = uri.path();
    let file = ASSETS.iter().find(|a| a.0 == path).or_else(|| {
        if path.starts_with("/assets/") || path.starts_with("/brand/") {
            return None;
        }
        ASSETS.iter().find(|a| a.0 == "/index.html")
    });
    match file {
        Some((_, mime, bytes)) => {
            ([(axum::http::header::CONTENT_TYPE, *mime)], *bytes).into_response()
        }
        None => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}
use serde_json::{Value as V, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower_http::services::{ServeDir, ServeFile};
async fn bridge(address: &str) -> Result<()> {
    let mut input = tokio::io::BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let http = transport::client()?;
    while let Some((line, framed)) = codec::rpc_frame(&mut input).await? {
        let mut response=match serde_json::from_str::<V>(&line){
                Ok(v)=>{
                    let id=v["id"].clone();
                    let mut req=http.post(format!("http://{address}/mcp")).json(&v);
                    if let Ok(token)=std::env::var("LIBRAPORT_ADMIN_TOKEN"){req=req.bearer_auth(token);}
                    let request=req.send().await;
                    if v.get("id").is_none(){continue;}
                    match request{
                        Ok(res) if res.status().is_success()=>transport::read(res).await.unwrap_or(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"Invalid response"}})),
                        _=>json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Start libraport serve"}})
                    }
                }
                Err(_)=>json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
            }.to_string();
        ensure!(response.len() <= codec::TOTAL, "response limit");
        if framed {
            output
                .write_all(format!("Content-Length: {}\r\n\r\n", response.len()).as_bytes())
                .await?;
        } else {
            response.push('\n');
        }
        output.write_all(response.as_bytes()).await?;
        output.flush().await?;
    }
    Ok(())
}
async fn doctor(path: &Path, address: &str, as_json: bool) -> Result<()> {
    let owned = path.to_owned();
    let (h, integrity, journal, judge) = tokio::task::spawn_blocking(move || -> Result<_> {
        let path = owned.as_path();
        let db = if path.exists() {
            vault::Vault::inspect(path)?
        } else {
            vault::Vault::open(Path::new(":memory:"))?
        };
        let integrity: String =
            db.tx(|tx| Ok(tx.query_row("PRAGMA quick_check", [], |r| r.get(0))?))?;
        let journal: String =
            db.tx(|tx| Ok(tx.query_row("PRAGMA journal_mode", [], |r| r.get(0))?))?;
        let judge = db.chain("Judge").is_ok_and(|chain| !chain.is_empty());
        let h = Hub::new(db)?;
        Ok((h, integrity, journal, judge))
    })
    .await??;
    let checks = ingress::readiness(&h).await?;
    let busy = tokio::net::TcpStream::connect(address).await.is_ok();
    if as_json {
        println!(
            "{}",
            json!({"sqlite":integrity,"journal":journal,"judge_bound":judge,"initialized":path.exists(),"address":address,"busy":busy,"checks":checks})
        );
    } else {
        println!(
            "SQLite {integrity} ({journal})\nJudge bound: {judge}\n{address} {}",
            if busy { "in use" } else { "available" }
        );
        for row in checks.as_array().context("checks")? {
            println!("{}  {}", row["name"], row["ok"]);
        }
    }
    Ok(())
}
fn main() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let mut server = None;
    let result = runtime.block_on(run(&mut server));
    // Abort slow HTTP connections and drop their tickets before the final barrier.
    drop(runtime);
    if let Some((ledger, _lock)) = server {
        ledger.flush()?;
    }
    result
}

async fn run(server: &mut Option<(vault::Vault, std::fs::File)>) -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("mock-worker") {
        let mut task = Vec::new();
        tokio::io::stdin()
            .take(codec::FRAME as u64)
            .read_to_end(&mut task)
            .await?;
        println!(
            "{}",
            json!({"type":"item.completed","item":{"type":"agent_message","text":format!("Mock CLI received {} bytes",task.len())}})
        );
        return Ok(());
    }
    let address = match std::env::var("LIBRAPORT_BIND") {
        Ok(addr) => addr,
        Err(_) => format!(
            "127.0.0.1:{}",
            std::env::var("LIBRAPORT_PORT")
                .unwrap_or_else(|_| "8787".into())
                .parse::<u16>()?
        ),
    };
    ensure!(
        address.parse::<std::net::SocketAddr>()?.ip().is_loopback(),
        "loopback required"
    );
    let dir = PathBuf::from(
        std::env::var_os("LIBRAPORT_DATA_DIR")
            .or_else(|| std::env::var_os("LIBRAPORT_HOME"))
            .unwrap_or_else(|| ".libraport".into()),
    );
    let path = dir.join("hub.sqlite");
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => return bridge(&address).await,
        Some("doctor") => {
            return doctor(&path, &address, std::env::args().any(|a| a == "--json")).await;
        }
        Some("serve") => {}
        _ => {
            println!("libraport 0.5.0\nserve | mcp | doctor [--json]");
            return Ok(());
        }
    }
    let listener = tokio::net::TcpListener::bind(&address).await?;
    std::fs::create_dir_all(&dir)?;
    let guard = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("server.lock"))?;
    guard.try_lock()?;
    let (db, h) = tokio::task::spawn_blocking(move || -> Result<_> {
        let db = vault::Vault::open(&path)?;
        let mut h = Hub::new(db.clone())?;
        h.data = dir.canonicalize()?;
        h.recover()?;
        Ok((db, h))
    })
    .await??;
    worktree::recover(&h).await?;
    *server = Some((db.clone(), guard));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let _ = db
                .run(|db| {
                    db.tx(|tx| {
                        tx.execute("DELETE FROM samples WHERE expires<=unixepoch()", [])?;
                        Ok(())
                    })
                })
                .await;
        }
    });
    let stopping = h.stopping.clone();
    let app = ingress::router(h);
    let web = std::env::var_os("LIBRAPORT_WEB").map(PathBuf::from);
    let app = if let Some(path) =
        web.or_else(|| ASSETS.is_empty().then(|| PathBuf::from("web/dist")))
    {
        app.fallback_service(ServeDir::new(&path).fallback(ServeFile::new(path.join("index.html"))))
    } else {
        app.fallback(axum::routing::get(embedded))
    };
    println!("LibraPort · 枢衡 v0.5.0 http://{address}");
    let listener = listener.tap_io(|socket| {
        let _ = socket.set_nodelay(true);
    });
    let mut draining = stopping.subscribe();
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown().await;
            stopping.send_replace(true);
        })
        .into_future();
    tokio::select! {
        result=served=>result?,
        _=async {
            let _=draining.wait_for(|v|*v).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }=>{}
    }
    Ok(())
}
async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
