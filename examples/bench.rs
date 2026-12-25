//! Release-only loopback harness. The mock and clients stay outside the measured service.
use anyhow::{Context, Result, ensure};
use axum::serve::ListenerExt;
use axum::{
    Json, Router,
    body::Body,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    time::{sleep, timeout},
};

static CLOSED: AtomicUsize = AtomicUsize::new(0);
static FAILURES: AtomicUsize = AtomicUsize::new(0);
struct Upstream;
impl Drop for Upstream {
    fn drop(&mut self) {
        CLOSED.fetch_add(1, Ordering::SeqCst);
    }
}
async fn chat(Json(body): Json<Value>) -> Response {
    if body["stream"] != true {
        return Json(json!({"choices":[{"message":{"content":"ok"}}]})).into_response();
    }
    let hold = body["messages"][0]["content"] == "hold";
    let frames = async_stream::stream! {
        let _guard=hold.then_some(()).map(|_|Upstream);
        yield Ok::<_,std::convert::Infallible>("data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n");
        if hold{std::future::pending::<()>().await;}
        yield Ok("data: [DONE]\n\n");
    };
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(frames),
    )
        .into_response()
}
async fn mock() -> Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let mut app = Router::new().route("/chat/completions", post(chat));
    for prefix in ["", "/429", "/503"] {
        app = app.route(
            &format!("{prefix}/models"),
            get(|| async { Json(json!({"data":[{"id":"bench"}]})) }),
        );
    }
    for code in [
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        app = app.route(
            &format!("/{}/chat/completions", code.as_u16()),
            post(move || async move {
                FAILURES.fetch_add(1, Ordering::SeqCst);
                code
            }),
        );
    }
    tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|s| {
                let _ = s.set_nodelay(true);
            }),
            app,
        )
        .await
    });
    Ok(format!("http://{addr}"))
}
async fn admin(client: &Client, url: &str, op: &str, data: Value) -> Result<Value> {
    Ok(client
        .post(format!("{url}/api/admin/{op}"))
        .header("x-libraport", "console")
        .json(&data)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}
fn request(model: &str, sse: bool, text: &str) -> Value {
    json!({"model":model,"stream":sse,"messages":[{"role":"user","content":text}]})
}
async fn burst(
    client: &Client,
    url: &str,
    key: &str,
    model: &str,
    sse: bool,
    n: usize,
    count: usize,
) -> Result<Vec<f64>> {
    let mut times: Vec<f64> = stream::iter(0..count)
        .map(|_| async {
            let req = client
                .post(url)
                .bearer_auth(key)
                .json(&request(model, sse, "ping"));
            let start = Instant::now();
            let data = req.send().await?.error_for_status()?.bytes().await?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            ensure!(
                data.windows(2).any(|w| w == b"ok") && (!sse || data.ends_with(b"[DONE]\n\n")),
                "invalid completion"
            );
            Ok::<_, anyhow::Error>(ms)
        })
        .buffer_unordered(n)
        .try_collect()
        .await?;
    times.sort_by(f64::total_cmp);
    Ok(times)
}
#[cfg(target_os = "linux")]
fn rss(pid: u32) -> Result<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    Ok(status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .context("VmRSS")?
        .parse()?)
}
#[cfg(not(target_os = "linux"))]
fn rss(pid: u32) -> Result<u64> {
    #[cfg(windows)]
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            &format!("(Get-Process -Id {pid}).WorkingSet64 -shr 10"),
        ])
        .output()?;
    #[cfg(not(windows))]
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()?;
    Ok(std::str::from_utf8(&output.stdout)?.trim().parse()?)
}
async fn measure(base: &str, pid: u32) -> Result<()> {
    let client = Client::builder()
        .tcp_nodelay(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    let upstream = mock().await?;
    timeout(Duration::from_secs(10), async {
        while admin(&client, base, "state", json!({})).await.is_err() {
            sleep(Duration::from_millis(50)).await
        }
    })
    .await?;
    for name in ["backup", "429", "503"] {
        let url = if name == "backup" {
            upstream.clone()
        } else {
            format!("{upstream}/{name}")
        };
        admin(
            &client,
            base,
            "save",
            json!({"name":name,"kind":"openai","model":"bench","url":url,"key":"mock"}),
        )
        .await?;
        if name != "backup" {
            admin(
                &client,
                base,
                "alias",
                json!({"id":name,"chain":[name,"backup"]}),
            )
            .await?;
        }
    }
    admin(
        &client,
        base,
        "alias",
        json!({"id":"bench","chain":["backup"]}),
    )
    .await?;
    let issued = admin(&client, base, "issue", json!({"rpm":20000,"quota":20000})).await?;
    let key = issued["key"].as_str().context("key")?;
    let proxy = format!("{base}/v1/chat/completions");
    let direct = format!("{upstream}/chat/completions");
    for sse in [false, true] {
        for n in [1, 20, 100] {
            burst(&client, &direct, "mock", "bench", sse, n, n).await?;
            burst(&client, &proxy, key, "bench", sse, n, n).await?;
            let baseline = burst(&client, &direct, "mock", "bench", sse, n, 500).await?;
            let routed = burst(&client, &proxy, key, "bench", sse, n, 500).await?;
            print!("sse={sse} n={n} direct/proxy/delta ms");
            for idx in [249, 474, 494] {
                print!(
                    " {:.3}/{:.3}/{:.3}",
                    baseline[idx],
                    routed[idx],
                    routed[idx] - baseline[idx]
                );
            }
            println!();
        }
    }
    for code in ["503", "429"] {
        let elapsed = burst(&client, &proxy, key, code, false, 1, 1).await?;
        ensure!(
            FAILURES.swap(0, Ordering::SeqCst) == 1,
            "primary not called"
        );
        println!("{code} to backup {:.3} ms", elapsed[0]);
    }
    let mut streams = stream::iter(0..100)
        .map(|_| async {
            let mut r = client
                .post(&proxy)
                .bearer_auth(key)
                .json(&request("bench", true, "hold"))
                .send()
                .await?
                .error_for_status()?;
            r.chunk().await?.context("missing first frame")?;
            Ok::<_, anyhow::Error>(r)
        })
        .buffer_unordered(100);
    let mut held = vec![];
    let mut peak = rss(pid)?;
    while let Some(response) = streams.try_next().await? {
        held.push(response);
        peak = peak.max(rss(pid)?);
    }
    ensure!(CLOSED.load(Ordering::SeqCst) == 0, "premature close");
    let start = Instant::now();
    drop(held);
    while CLOSED.load(Ordering::SeqCst) < 100 && start.elapsed() < Duration::from_secs(2) {
        sleep(Duration::from_millis(1)).await;
    }
    let closed = CLOSED.load(Ordering::SeqCst);
    println!(
        "100 SSE peak RSS {peak} KiB, cleaned {closed}/100 in {:.3} ms",
        start.elapsed().as_secs_f64() * 1000.
    );
    ensure!(closed == 100, "upstream leak");
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    let status = tokio::process::Command::new(env!("CARGO"))
        .args(["build", "--release", "--locked", "--bin", "libraport"])
        .status()
        .await?;
    ensure!(status.success(), "release build");
    let dir = std::env::temp_dir().join(format!("lp-bench-{}", std::process::id()));
    let exe: PathBuf = std::env::current_exe()?
        .parent()
        .and_then(|p| p.parent())
        .context("release directory")?
        .join(format!("libraport{}", std::env::consts::EXE_SUFFIX));
    let addr = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
    std::fs::create_dir(&dir)?;
    let mut child = tokio::process::Command::new(exe)
        .arg("serve")
        .env("LIBRAPORT_BIND", addr.to_string())
        .env("LIBRAPORT_DATA_DIR", &dir)
        .env_remove("LIBRAPORT_ADMIN_TOKEN")
        .env_remove("LIBRAPORT_MASTER_KEY")
        .env("NO_PROXY", "127.0.0.1")
        .kill_on_drop(true)
        .spawn()?;
    let result = measure(&format!("http://{addr}"), child.id().context("pid")?).await;
    child.kill().await?;
    std::fs::remove_dir_all(dir)?;
    result
}
